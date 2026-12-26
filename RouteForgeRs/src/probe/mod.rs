//! Entry probe layer (G1): Cloudflare IP ranges, candidate sampling,
//! TCP coarse screen, then TLS + trace colo + download fine measurement.
//!
//! Acceptance metric (user decision 2026-12-26, upgraded v0.6.3):
//! true-connect latency **median <= 130 ms AND p95 < 300 ms**, both
//! hard gates; jitter / throughput are recorded for stability.

use crate::engine;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

pub const CF_IPS_V4_URL_HOST: &str = "www.cloudflare.com";
pub const CF_IPS_V4_PATH: &str = "/ips-v4";
pub const SOURCE_CACHE_NAME: &str = "cloudflare-ips-v4";
/// Snapshot of the official ranges, used only when the live fetch fails
/// and no cache exists yet. Refreshed from the official list at runtime.
pub const FALLBACK_RANGES: &str = "\
173.245.48.0/20\n103.21.244.0/22\n103.22.200.0/22\n103.31.4.0/22\n\
141.101.64.0/18\n108.162.192.0/18\n190.93.240.0/20\n188.114.96.0/20\n\
197.234.240.0/22\n198.41.128.0/17\n162.158.0.0/15\n104.16.0.0/13\n\
104.24.0.0/14\n172.64.0.0/13\n131.0.72.0/22\n";

const TCP_SAMPLES: usize = 3;
const TCP_TIMEOUT: Duration = Duration::from_millis(1200);
const TLS_TIMEOUT: Duration = Duration::from_secs(8);
const DOWNLOAD_BYTES: usize = 1_000_000;
const DOWNLOAD_MAX_TIME: Duration = Duration::from_secs(5);
const SPEED_HOST: &str = "speed.cloudflare.com";
/// Cloudflare alternate HTTPS ports. Field evidence 2026-12-26: for
/// the user's own domain SNI, fast entries were TLS-reset on 443
/// while a slow one occasionally passed — SNI interference is often
/// port-specific, so reset entries get retested on these ports and
/// the working port becomes the entry's port (results + export).
pub const ALT_HTTPS_PORTS: [u16; 5] = [8443, 2053, 2083, 2087, 2096];

/// One candidate entry IP to probe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryCandidate {
    pub ip: String,
    pub port: u16,
}

/// Aggregated measurement for one entry (mirrors `entry_results`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryMeasurement {
    pub ip: String,
    pub port: u16,
    pub tcp_samples_ms: Vec<f64>,
    /// Per-sample error text, aligned with attempted samples (None = ok).
    #[serde(default)]
    pub sample_errors: Vec<Option<String>>,
    pub tcp_median_ms: Option<f64>,
    pub tcp_p95_ms: Option<f64>,
    #[serde(default)]
    pub jitter_ms: Option<f64>,
    pub tls_ms: Option<f64>,
    /// TLS + HTTP response received from the verification host
    /// (trace or root path). This is the only "verified" signal:
    /// TCP/download success does not imply the entry carries traffic
    /// for the user's domain SNI (field-verified 2026-12-26).
    #[serde(default)]
    pub http_ok: bool,
    /// WebSocket upgrade probe against the verification host (v0.6.4):
    /// Some(true) = HTTP 101 received, Some(false) = upgrade failed
    /// (reset/timeout/non-101), None = not probed. Field lesson:
    /// trace/root can pass while websocket is forcibly closed.
    #[serde(default)]
    pub ws_ok: Option<bool>,
    #[serde(default)]
    pub ws_error: Option<String>,
    pub download_mbps: Option<f64>,
    pub colo: Option<String>,
    pub score: Option<f64>,
    /// True once TLS/trace/download fine measurement has run.
    #[serde(default)]
    pub fine_done: bool,
    /// Verification only passed on an alternate HTTPS port after the
    /// primary port was reset (v0.6.5); `port` already holds the
    /// working port, this flags why it is not 443.
    #[serde(default)]
    pub alt_port_used: bool,
    #[serde(default)]
    pub error: Option<String>,
}

impl EntryMeasurement {
    fn failed(candidate: &EntryCandidate, errors: Vec<Option<String>>, msg: String) -> Self {
        Self {
            ip: candidate.ip.clone(),
            port: candidate.port,
            tcp_samples_ms: Vec::new(),
            sample_errors: errors,
            tcp_median_ms: None,
            tcp_p95_ms: None,
            jitter_ms: None,
            tls_ms: None,
            http_ok: false,
            ws_ok: None,
            ws_error: None,
            download_mbps: None,
            colo: None,
            score: None,
            fine_done: false,
            alt_port_used: false,
            error: Some(msg),
        }
    }

    /// Verified = TLS + HTTP response from the verification host.
    /// TCP or download success alone does NOT count: entry usability
    /// for a given domain SNI varies per IP (websocket may be reset
    /// even when TCP/download pass).
    pub fn verified(&self) -> bool {
        self.http_ok && self.tls_ms.is_some()
    }

    /// Dual acceptance gates (v0.6.3): median <=130ms and p95 <300ms.
    /// Primary export group membership (v0.6.4): verified AND dual
    /// gates pass AND websocket not known-broken. When at least one
    /// entry in the scan proved WS works on this host
    /// (`any_ws_ok`), WS-failed/unknown entries are demoted out of
    /// the primary group; when no entry proved WS (host may not be
    /// a websocket endpoint at all), WS state does not block export.
    pub fn export_primary(&self, any_ws_ok: bool) -> bool {
        self.verified() && self.acceptance_pass() && (!any_ws_ok || self.ws_ok == Some(true))
    }

    pub fn acceptance_pass(&self) -> bool {
        self.tcp_median_ms
            .is_some_and(|ms| engine::acceptance_pass(ms, self.tcp_p95_ms))
    }

    pub fn recompute_score(&mut self) {
        let verified = self.verified();
        self.score = self.tcp_median_ms.map(|m| {
            engine::entry_score(
                m,
                self.tcp_p95_ms,
                self.jitter_ms,
                self.tls_ms,
                self.download_mbps,
                verified,
                self.fine_done,
                self.ws_ok,
            )
        });
    }
}

/// Parameters for an entry scan, bound to GUI controls + `settings`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryScanParams {
    pub candidate_count: usize,
    pub concurrency: usize,
    pub port: u16,
    pub top_n: usize,
    /// How many coarse-screen winners get TLS/trace/download fine tests.
    #[serde(default = "default_fine_count")]
    pub fine_count: usize,
    /// SNI/Host used for TLS + trace probes.
    #[serde(default = "default_test_host")]
    pub test_host: String,
}

fn default_fine_count() -> usize {
    100
}
fn default_test_host() -> String {
    "www.cloudflare.com".to_string()
}

impl Default for EntryScanParams {
    fn default() -> Self {
        Self {
            candidate_count: 2000,
            concurrency: 200,
            port: 443,
            top_n: 20,
            fine_count: default_fine_count(),
            test_host: default_test_host(),
        }
    }
}

impl EntryScanParams {
    /// JSON snapshot stored in `runs.params_json` for each scan.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

// ---------- IP ranges & sampling ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Range {
    pub network: u32,
    pub prefix: u8,
}

impl Ipv4Range {
    pub fn size(&self) -> u64 {
        1u64 << (32 - self.prefix as u64)
    }
    #[allow(dead_code)] // exercised by tests; handy for future filters
    pub fn contains(&self, ip: u32) -> bool {
        if self.prefix == 0 {
            return true;
        }
        let mask = u32::MAX << (32 - self.prefix);
        ip & mask == self.network & mask
    }
}

pub fn parse_ranges(text: &str) -> Vec<Ipv4Range> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (ip, prefix) = line.split_once('/')?;
            let addr: Ipv4Addr = ip.trim().parse().ok()?;
            let prefix: u8 = prefix.trim().parse().ok()?;
            if prefix > 32 {
                return None;
            }
            Some(Ipv4Range {
                network: u32::from(addr),
                prefix,
            })
        })
        .collect()
}

/// Deterministic xorshift64* PRNG: sampling is reproducible for a given
/// seed (tests), while real scans seed from the clock for fresh picks.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next_u64() % n
        }
    }
}

/// Sample `count` candidates spread evenly across all ranges (every range
/// is covered), random offset inside each range, duplicates removed.
pub fn sample_candidates(
    ranges: &[Ipv4Range],
    count: usize,
    port: u16,
    seed: u64,
) -> Vec<EntryCandidate> {
    if ranges.is_empty() || count == 0 {
        return Vec::new();
    }
    let mut rng = Rng::new(seed);
    let per_range = count / ranges.len();
    let remainder = count % ranges.len();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(count);
    for (i, range) in ranges.iter().enumerate() {
        let want = per_range + usize::from(i < remainder);
        let size = range.size();
        // Skip network/broadcast addresses on normal-sized ranges.
        let (lo, span) = if size > 4 {
            (1u64, size - 2)
        } else {
            (0u64, size)
        };
        let mut placed = 0usize;
        let mut guard = 0usize;
        while placed < want && guard < want * 20 + 20 {
            guard += 1;
            let offset = lo + rng.below(span);
            let ip = range.network.wrapping_add(offset as u32);
            if seen.insert(ip) {
                out.push(EntryCandidate {
                    ip: Ipv4Addr::from(ip).to_string(),
                    port,
                });
                placed += 1;
            }
        }
    }
    // Shuffle so coarse-scan order mixes ranges (progress stays even).
    for i in (1..out.len()).rev() {
        let j = rng.below(i as u64 + 1) as usize;
        out.swap(i, j);
    }
    out
}

// ---------- TLS plumbing ----------

pub(crate) fn tls_connector() -> TlsConnector {
    connector_with_roots(RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
}

pub(crate) fn connector_with_roots(roots: RootCertStore) -> TlsConnector {
    // ring provider chosen deliberately: pure-Rust build + easy Windows
    // cross-compile; post-quantum key exchange is unnecessary for probes.
    #[allow(deprecated)]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .expect("ring provider supports default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    // We speak HTTP/1.1 only; advertise it so edges don't pick h2.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    TlsConnector::from(Arc::new(config))
}

pub(crate) fn classify_io_error(stage: &str, e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    let msg = e.to_string().to_ascii_lowercase();
    if msg.contains("certificate") || msg.contains("cert") && msg.contains("invalid") {
        return format!("{stage}:cert");
    }
    let kind = match e.kind() {
        TimedOut => "timeout",
        ConnectionRefused => "refused",
        ConnectionReset | ConnectionAborted => "reset",
        HostUnreachable | NetworkUnreachable => "unreachable",
        InvalidData => "tls-invalid-data",
        _ => "io",
    };
    format!("{stage}:{kind}")
}

/// Minimal HTTP/1.1 response split: returns (status, body), decoding
/// chunked transfer encoding when present.
pub fn parse_http_response(raw: &[u8]) -> Option<(u16, Vec<u8>)> {
    let split = find_subslice(raw, b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status: u16 = head.split_whitespace().nth(1)?.parse().ok()?;
    let body = &raw[split + 4..];
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    if chunked {
        Some((status, decode_chunked(body)))
    } else {
        Some((status, body.to_vec()))
    }
}

/// True when a full HTTP response (headers + body per Content-Length
/// or chunked terminator) has arrived. Edges/workers often keep the
/// connection alive despite `Connection: close`; waiting for EOF then
/// times out and used to discard an already-complete trace response
/// (field report: TLS/colo empty while download worked).
fn http_response_complete(raw: &[u8]) -> bool {
    let Some(split) = find_subslice(raw, b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let body = &raw[split + 4..];
    if head.contains("transfer-encoding: chunked") {
        return find_subslice(body, b"\r\n0\r\n\r\n").is_some() || body.starts_with(b"0\r\n\r\n");
    }
    for line in head.lines() {
        if let Some(v) = line.strip_prefix("content-length:") {
            if let Ok(len) = v.trim().parse::<usize>() {
                return body.len() >= len;
            }
        }
    }
    false
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode_chunked(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let Some(line_end) = find_subslice(&body[pos..], b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&body[pos..pos + line_end]).into_owned();
        let Ok(size) = usize::from_str_radix(size_str.trim(), 16) else {
            break;
        };
        pos += line_end + 2;
        if size == 0 {
            break;
        }
        let end = (pos + size).min(body.len());
        out.extend_from_slice(&body[pos..end]);
        pos = end + 2; // trailing CRLF
    }
    out
}

/// Parse one `key=value` field from a `/cdn-cgi/trace` body.
pub fn parse_trace_field(body: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    body.lines().find_map(|line| {
        line.strip_prefix(&prefix)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// Parse `colo=XXX` from a `/cdn-cgi/trace` body.
pub fn parse_trace_colo(body: &str) -> Option<String> {
    parse_trace_field(body, "colo")
}

pub async fn https_get_via_ip(
    ip: IpAddr,
    port: u16,
    host: &str,
    path: &str,
    max_body: usize,
) -> Result<(u16, Vec<u8>, f64), String> {
    https_get_via_ip_with(
        &tls_connector(),
        ip,
        port,
        host,
        path,
        max_body,
        TLS_TIMEOUT,
    )
    .await
}

async fn https_get_via_ip_with(
    connector: &TlsConnector,
    ip: IpAddr,
    port: u16,
    host: &str,
    path: &str,
    max_body: usize,
    timeout: Duration,
) -> Result<(u16, Vec<u8>, f64), String> {
    let addr = SocketAddr::new(ip, port);
    let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr))
        .await
        .map_err(|_| "tcp:timeout".to_string())?
        .map_err(|e| classify_io_error("tcp", &e))?;
    let server_name =
        ServerName::try_from(host.to_string()).map_err(|_| "tls:bad-host".to_string())?;
    let started = Instant::now();
    let mut tls = tokio::time::timeout(timeout, connector.connect(server_name, tcp))
        .await
        .map_err(|_| "tls:timeout".to_string())?
        .map_err(|e| classify_io_error("tls", &e))?;
    let tls_ms = started.elapsed().as_secs_f64() * 1000.0;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: RouteForgeRs\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| classify_io_error("http-write", &e))?;
    let mut raw = Vec::with_capacity(8192);
    let mut buf = [0u8; 8192];
    loop {
        match tokio::time::timeout(timeout, tls.read(&mut buf)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > max_body + 65536 || http_response_complete(&raw) {
                    break;
                }
            }
            Ok(Err(e)) => {
                if parse_http_response(&raw).is_some() {
                    break; // salvage complete-enough response
                }
                return Err(classify_io_error("http-read", &e));
            }
            Err(_) => {
                if parse_http_response(&raw).is_some() {
                    break; // keep-alive edge: response already arrived
                }
                return Err("http:timeout".to_string());
            }
        }
    }
    let (status, body) =
        parse_http_response(&raw).ok_or_else(|| "http:bad-response".to_string())?;
    Ok((status, body, tls_ms))
}

/// WebSocket upgrade probe (v0.6.4): TLS to the entry IP with
/// SNI/Host = verification host, send an RFC 6455 upgrade request
/// for path "/" and require HTTP 101. This is the exact handshake
/// V2rayN performs; entries can pass trace/root yet have websocket
/// forcibly closed (user field report 2026-12-26), so this probe is
/// what separates "looks alive" from "carries the node traffic".
/// Limitation: assumes the WS path is "/" (edgetunnel default and
/// the user's node config); a custom path deployment may report
/// ws:http-404 here while still working in the client.
async fn ws_probe_with(
    connector: &TlsConnector,
    ip: IpAddr,
    port: u16,
    host: &str,
    timeout: Duration,
) -> Result<f64, String> {
    let addr = SocketAddr::new(ip, port);
    let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr))
        .await
        .map_err(|_| "ws-tcp:timeout".to_string())?
        .map_err(|e| classify_io_error("ws-tcp", &e))?;
    let server_name =
        ServerName::try_from(host.to_string()).map_err(|_| "ws:bad-host".to_string())?;
    let started = Instant::now();
    let mut tls = tokio::time::timeout(timeout, connector.connect(server_name, tcp))
        .await
        .map_err(|_| "ws-tls:timeout".to_string())?
        .map_err(|e| classify_io_error("ws-tls", &e))?;
    // Fixed sample nonce (RFC 6455 example); no data is exchanged
    // beyond the handshake, the connection is dropped right after.
    let req = format!(
        "GET / HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nUser-Agent: RouteForgeRs\r\n\r\n"
    );
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| classify_io_error("ws-write", &e))?;
    let mut raw = Vec::with_capacity(2048);
    let mut buf = [0u8; 2048];
    loop {
        match tokio::time::timeout(timeout, tls.read(&mut buf)).await {
            Ok(Ok(0)) => {
                return Err(if raw.is_empty() {
                    "ws:closed".to_string()
                } else {
                    "ws:bad-response".to_string()
                })
            }
            Ok(Ok(n)) => {
                raw.extend_from_slice(&buf[..n]);
                if find_subslice(&raw, b"\r\n\r\n").is_some() || raw.len() > 16384 {
                    break;
                }
            }
            Ok(Err(e)) => {
                if raw.is_empty() {
                    return Err(classify_io_error("ws", &e));
                }
                break;
            }
            Err(_) => return Err("ws:timeout".to_string()),
        }
    }
    let head = String::from_utf8_lossy(&raw).into_owned();
    let status: Option<u16> = head.split_whitespace().nth(1).and_then(|s| s.parse().ok());
    match status {
        Some(101) => Ok(started.elapsed().as_secs_f64() * 1000.0),
        Some(code) => Err(format!("ws:http-{code}")),
        None => Err("ws:bad-response".to_string()),
    }
}

/// Normalize a user-typed host: strips scheme, path, port and trailing
/// dot, lowercases. Pasting "https://node.example.cc/" as the
/// verification domain must not silently break SNI (v0.6.2 field fix).
pub fn normalize_host(raw: &str) -> String {
    let mut h = raw.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = h.strip_prefix(scheme) {
            h = rest.to_string();
        }
    }
    if let Some((host, _)) = h.split_once('/') {
        h = host.to_string();
    }
    if let Some((host, _)) = h.rsplit_once(':') {
        if !host.is_empty() {
            h = host.to_string();
        }
    }
    h.trim_end_matches('.').to_string()
}

/// Time ONE connection + TLS handshake through a fixed IP with
/// SNI = host, returning total ms (TCP connect + TLS handshake).
///
/// v0.6.2 timing definition: this used to also send an HTTP GET and
/// wait for response headers, so target-site server processing,
/// redirects and heavy pages inflated the "exit latency" to 1.3s+
/// (user field report: SG exit leg 1286ms). Latency means the
/// connection round trips, not the target's time-to-first-byte.
/// Failed/timed-out attempts return Err and never enter the median.
pub async fn https_probe_timing(ip: IpAddr, port: u16, host: &str) -> Result<f64, String> {
    const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
    let connector = tls_connector();
    let addr = SocketAddr::new(ip, port);
    let started = Instant::now();
    let tcp = tokio::time::timeout(PROBE_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| "tcp:timeout".to_string())?
        .map_err(|e| classify_io_error("tcp", &e))?;
    let server_name =
        ServerName::try_from(host.to_string()).map_err(|_| "tls:bad-host".to_string())?;
    tokio::time::timeout(PROBE_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| "tls:timeout".to_string())?
        .map_err(|e| classify_io_error("tls", &e))?;
    Ok(started.elapsed().as_secs_f64() * 1000.0)
}

/// Fetch the official Cloudflare IPv4 ranges (normal DNS + TLS).
pub async fn fetch_cf_ranges() -> Result<String, String> {
    let mut last_err = String::new();
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((CF_IPS_V4_URL_HOST, 443))
        .await
        .map_err(|e| classify_io_error("dns", &e))?
        .collect();
    for addr in addrs {
        match https_get_via_ip(addr.ip(), 443, CF_IPS_V4_URL_HOST, CF_IPS_V4_PATH, 65536).await {
            Ok((200, body, _)) => {
                let text = String::from_utf8_lossy(&body).into_owned();
                if parse_ranges(&text).len() >= 5 {
                    return Ok(text);
                }
                last_err = "http:unexpected-body".to_string();
            }
            Ok((status, _, _)) => last_err = format!("http:status-{status}"),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

// ---------- probes ----------

/// Coarse probe: 3 TCP connects, median/p95/jitter. Never errors out;
/// failures are recorded inside the measurement.
pub async fn probe_tcp(candidate: EntryCandidate) -> EntryMeasurement {
    let Ok(ip) = candidate.ip.parse::<IpAddr>() else {
        return EntryMeasurement::failed(&candidate, vec![], "bad-ip".to_string());
    };
    let addr = SocketAddr::new(ip, candidate.port);
    let mut samples = Vec::with_capacity(TCP_SAMPLES);
    let mut errors = Vec::with_capacity(TCP_SAMPLES);
    for _ in 0..TCP_SAMPLES {
        let started = Instant::now();
        match tokio::time::timeout(TCP_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(_stream)) => {
                samples.push(started.elapsed().as_secs_f64() * 1000.0);
                errors.push(None);
            }
            Ok(Err(e)) => errors.push(Some(classify_io_error("tcp", &e))),
            Err(_) => errors.push(Some("tcp:timeout".to_string())),
        }
    }
    if samples.is_empty() {
        let msg = errors
            .iter()
            .flatten()
            .next()
            .cloned()
            .unwrap_or_else(|| "tcp:failed".to_string());
        return EntryMeasurement::failed(&candidate, errors, msg);
    }
    let mut m = EntryMeasurement {
        ip: candidate.ip.clone(),
        port: candidate.port,
        tcp_median_ms: engine::median(&samples),
        tcp_p95_ms: engine::p95(&samples),
        jitter_ms: engine::jitter(&samples),
        tcp_samples_ms: samples,
        sample_errors: errors,
        tls_ms: None,
        http_ok: false,
        ws_ok: None,
        ws_error: None,
        download_mbps: None,
        colo: None,
        score: None,
        fine_done: false,
        alt_port_used: false,
        error: None,
    };
    m.recompute_score();
    m
}

/// Fine probe: TLS handshake timing + trace colo on the test host, then a
/// bounded download-speed test on the speed host. Partial failures keep
/// whatever succeeded; the first error is recorded.
pub async fn probe_fine(m: EntryMeasurement, test_host: &str) -> EntryMeasurement {
    probe_fine_with(
        &tls_connector(),
        m,
        test_host,
        TLS_TIMEOUT,
        true,
        &ALT_HTTPS_PORTS,
    )
    .await
}

/// Fine probe with injectable connector/timeout so the local mock
/// testbed (src/probe/testbed.rs) can run the exact production path
/// against simulated edge faults without external network.
async fn probe_fine_with(
    connector: &TlsConnector,
    mut m: EntryMeasurement,
    test_host: &str,
    timeout: Duration,
    do_download: bool,
    alt_ports: &[u16],
) -> EntryMeasurement {
    m.fine_done = true;
    let Ok(ip) = m.ip.parse::<IpAddr>() else {
        return m;
    };
    // One retry on timeout/reset: SNI interference is often transient,
    // and a single failure should not mark a good entry unverified.
    let mut trace_result = https_get_via_ip_with(
        connector,
        ip,
        m.port,
        test_host,
        "/cdn-cgi/trace",
        65536,
        timeout,
    )
    .await;
    if let Err(e) = &trace_result {
        if e.contains("timeout") || e.contains("reset") {
            trace_result = https_get_via_ip_with(
                connector,
                ip,
                m.port,
                test_host,
                "/cdn-cgi/trace",
                65536,
                timeout,
            )
            .await;
        }
    }
    match trace_result {
        Ok((200, body, tls_ms)) => {
            m.tls_ms = Some(tls_ms);
            m.http_ok = true;
            m.colo = parse_trace_colo(&String::from_utf8_lossy(&body));
            if m.colo.is_none() {
                // Verified, but trace carried no colo: say so instead
                // of a bare "unknown" landing (v0.6.2).
                m.error = Some("trace:no-colo".to_string());
            }
        }
        Ok((status, _, tls_ms)) => {
            // Any HTTP response proves TLS+HTTP path works for this SNI.
            m.tls_ms = Some(tls_ms);
            m.http_ok = true;
            m.error = Some(format!("trace:http-{status}"));
        }
        Err(e) => {
            // Fallback: GET / on the verification host. Some setups
            // block /cdn-cgi/trace but serve the root path.
            match https_get_via_ip_with(connector, ip, m.port, test_host, "/", 16384, timeout).await
            {
                Ok((_, _, tls_ms)) => {
                    m.tls_ms = Some(tls_ms);
                    m.http_ok = true;
                    // Keep the trace failure as the colo-unknown reason.
                    m.error = Some(format!("trace:{e}"));
                }
                Err(_) => {
                    m.error = Some(e);
                }
            }
        }
    }
    // Alternate-port retest (v0.6.5): primary port TLS-reset (or
    // garbage instead of TLS) for this SNI does not mean the entry
    // is dead — interference is often 443-specific. Try the other
    // Cloudflare HTTPS ports; the first that answers becomes the
    // entry's port for results, scoring and export. Timeout is not
    // retried across ports (would multiply worst-case scan time).
    if !m.http_ok
        && m.error
            .as_deref()
            .is_some_and(|e| e.contains("reset") || e.contains("tls-invalid-data"))
    {
        let alt_timeout = timeout.min(Duration::from_secs(3));
        for &alt in alt_ports {
            if alt == m.port {
                continue;
            }
            if let Ok((status, body, tls_ms)) = https_get_via_ip_with(
                connector,
                ip,
                alt,
                test_host,
                "/cdn-cgi/trace",
                65536,
                alt_timeout,
            )
            .await
            {
                m.port = alt;
                m.alt_port_used = true;
                m.tls_ms = Some(tls_ms);
                m.http_ok = true;
                m.colo = parse_trace_colo(&String::from_utf8_lossy(&body));
                m.error = if status == 200 && m.colo.is_some() {
                    None
                } else if status == 200 {
                    Some("trace:no-colo".to_string())
                } else {
                    Some(format!("trace:http-{status}"))
                };
                break;
            }
        }
    }
    // WebSocket handshake: only meaningful once TLS+HTTP passed.
    if m.http_ok {
        match ws_probe_with(connector, ip, m.port, test_host, timeout).await {
            Ok(_) => {
                m.ws_ok = Some(true);
                m.ws_error = None;
            }
            Err(e) => {
                m.ws_ok = Some(false);
                m.ws_error = Some(e);
            }
        }
    }
    if do_download {
        match download_speed(ip, m.port).await {
            Ok(mbps) => m.download_mbps = Some(mbps),
            Err(e) => {
                if m.error.is_none() {
                    m.error = Some(e);
                }
            }
        }
    }
    m.recompute_score();
    m
}

async fn download_speed(ip: IpAddr, port: u16) -> Result<f64, String> {
    download_speed_with(&tls_connector(), ip, port, SPEED_HOST).await
}

async fn download_speed_with(
    connector: &TlsConnector,
    ip: IpAddr,
    port: u16,
    host: &str,
) -> Result<f64, String> {
    let addr = SocketAddr::new(ip, port);
    let tcp = tokio::time::timeout(TLS_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| "download-tcp:timeout".to_string())?
        .map_err(|e| classify_io_error("download-tcp", &e))?;
    let server_name =
        ServerName::try_from(host.to_string()).map_err(|_| "tls:bad-host".to_string())?;
    let mut tls = tokio::time::timeout(TLS_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| "download-tls:timeout".to_string())?
        .map_err(|e| classify_io_error("download-tls", &e))?;
    let req = format!(
        "GET /__down?bytes={DOWNLOAD_BYTES} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: RouteForgeRs\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    let started = Instant::now();
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| classify_io_error("download-write", &e))?;
    // Read headers first, then count body bytes until done or time cap.
    let mut header_buf = Vec::with_capacity(4096);
    let mut buf = [0u8; 16384];
    let mut body_bytes = 0usize;
    let mut headers_done = false;
    loop {
        if started.elapsed() > DOWNLOAD_MAX_TIME {
            break;
        }
        let read = tokio::time::timeout(Duration::from_secs(2), tls.read(&mut buf)).await;
        match read {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                if headers_done {
                    body_bytes += n;
                } else {
                    header_buf.extend_from_slice(&buf[..n]);
                    if let Some(split) = find_subslice(&header_buf, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&header_buf[..split]).into_owned();
                        if !head.contains(" 200") {
                            return Err("download:http-status".to_string());
                        }
                        headers_done = true;
                        body_bytes += header_buf.len() - (split + 4);
                    }
                }
                if body_bytes >= DOWNLOAD_BYTES {
                    break;
                }
            }
            Ok(Err(e)) => {
                if body_bytes < 65536 {
                    return Err(classify_io_error("download-read", &e));
                }
                break;
            }
            Err(_) => break,
        }
    }
    let secs = started.elapsed().as_secs_f64();
    if body_bytes < 65536 || secs <= 0.0 {
        return Err("download:too-few-bytes".to_string());
    }
    Ok(body_bytes as f64 * 8.0 / secs / 1_000_000.0)
}

#[cfg(test)]
mod testbed;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_json_roundtrip() {
        let params = EntryScanParams::default();
        let json = params.to_json();
        let back: EntryScanParams = serde_json::from_str(&json).unwrap();
        assert_eq!(back.candidate_count, 2000);
        assert_eq!(back.concurrency, 200);
        assert_eq!(back.port, 443);
        assert_eq!(back.fine_count, 100);
        // Old stored params (pre-G1) still deserialize with defaults.
        let old: EntryScanParams = serde_json::from_str(
            r#"{"candidate_count":500,"concurrency":50,"port":443,"top_n":10}"#,
        )
        .unwrap();
        assert_eq!(old.fine_count, 100);
        assert_eq!(old.test_host, "www.cloudflare.com");
    }

    #[test]
    fn normalize_host_strips_scheme_path_port() {
        assert_eq!(
            normalize_host("https://Node.Example.cc/"),
            "node.example.cc"
        );
        assert_eq!(normalize_host(" node.example.cc:443 "), "node.example.cc");
        assert_eq!(normalize_host("www.cloudflare.com."), "www.cloudflare.com");
        assert_eq!(normalize_host(""), "");
    }

    #[test]
    fn parse_ranges_and_fallback() {
        let ranges = parse_ranges(FALLBACK_RANGES);
        assert_eq!(ranges.len(), 15);
        assert!(ranges
            .iter()
            .any(|r| r.contains(u32::from(Ipv4Addr::new(104, 16, 0, 1)))));
        assert_eq!(parse_ranges("junk\n1.2.3.0/33\n").len(), 0);
    }

    #[test]
    fn sampling_covers_ranges_and_is_deterministic() {
        let ranges = parse_ranges(FALLBACK_RANGES);
        let a = sample_candidates(&ranges, 300, 443, 42);
        let b = sample_candidates(&ranges, 300, 443, 42);
        assert_eq!(a.len(), 300);
        assert_eq!(
            a.iter().map(|c| &c.ip).collect::<Vec<_>>(),
            b.iter().map(|c| &c.ip).collect::<Vec<_>>()
        );
        // Every range represented, no duplicates, all inside some range.
        let mut ips: Vec<u32> = a
            .iter()
            .map(|c| u32::from(c.ip.parse::<Ipv4Addr>().unwrap()))
            .collect();
        ips.sort_unstable();
        ips.dedup();
        assert_eq!(ips.len(), 300);
        for range in &ranges {
            assert!(
                ips.iter().any(|ip| range.contains(*ip)),
                "range {:?} not covered",
                range
            );
        }
        assert!(sample_candidates(&[], 10, 443, 1).is_empty());
    }

    #[tokio::test]
    async fn https_get_and_download_against_local_tls_mock() {
        // Local TLS mock standing in for a Cloudflare edge IP: validates
        // SNI/Host handling, trace parsing and download byte counting
        // end to end (real endpoints verified separately; some networks
        // intercept direct egress so this must not depend on them).
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let cert = rcgen::generate_simple_self_signed(vec![
            "www.cloudflare.com".to_string(),
            "speed.cloudflare.com".to_string(),
        ])
        .unwrap();
        let cert_der = cert.cert.der().clone();
        let key_der = tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(
            cert.key_pair.serialize_der(),
        );
        #[allow(deprecated)]
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let server_config =
            tokio_rustls::rustls::ServerConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der.clone()], key_der.into())
                .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for i in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut tls = acceptor.accept(tcp).await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = tls.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                assert!(req.contains("Host: "), "request must carry Host: {req}");
                if i == 0 {
                    assert!(req.contains("/cdn-cgi/trace"));
                    let body = "fl=1\nh=www.cloudflare.com\ncolo=NRT\n";
                    // Keep-alive on purpose (regression): real edges may
                    // not close despite Connection: close; the client
                    // must finish on Content-Length, not wait for EOF.
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    tls.write_all(resp.as_bytes()).await.unwrap();
                    tls.flush().await.unwrap();
                    tokio::time::sleep(Duration::from_millis(300)).await;
                } else {
                    assert!(req.contains("/__down?bytes="));
                    let body = vec![b'x'; 200_000];
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    tls.write_all(head.as_bytes()).await.unwrap();
                    tls.write_all(&body).await.unwrap();
                }
                tls.shutdown().await.ok();
            }
        });

        let mut roots = RootCertStore::empty();
        roots.add(cert_der).unwrap();
        let connector = connector_with_roots(roots);
        let (status, body, _tls_ms) = https_get_via_ip_with(
            &connector,
            "127.0.0.1".parse().unwrap(),
            port,
            "www.cloudflare.com",
            "/cdn-cgi/trace",
            65536,
            TLS_TIMEOUT,
        )
        .await
        .unwrap();
        assert_eq!(status, 200);
        assert_eq!(
            parse_trace_colo(&String::from_utf8_lossy(&body)).as_deref(),
            Some("NRT")
        );
        let mbps = download_speed_with(
            &connector,
            "127.0.0.1".parse().unwrap(),
            port,
            "speed.cloudflare.com",
        )
        .await
        .unwrap();
        assert!(mbps > 0.0);
        server.await.unwrap();
    }

    #[test]
    fn http_completeness_keep_alive() {
        assert!(http_response_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello"
        ));
        assert!(!http_response_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel"
        ));
        assert!(http_response_complete(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
        ));
        assert!(!http_response_complete(b"HTTP/1.1 200 OK\r\n"));
    }

    #[test]
    fn trace_and_http_parsing() {
        let body = "fl=1\nh=www.cloudflare.com\ncolo=NRT\nloc=JP\n";
        assert_eq!(parse_trace_colo(body).as_deref(), Some("NRT"));
        assert_eq!(parse_trace_colo("no colo here"), None);
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let (status, body) = parse_http_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hello");
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let (_, body) = parse_http_response(chunked).unwrap();
        assert_eq!(body, b"hello world");
    }
}
