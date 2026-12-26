//! End-to-end probe (v0.7.0): the tool acts as a real client and
//! measures the whole route per entry x ProxyIP combination:
//! TCP -> outer TLS (SNI/Host = node domain) -> WebSocket upgrade
//! (path `/` or `/proxyip=<host:port>`) -> VLESS handshake (stored
//! UUID) -> inner TLS to the target site -> HTTP first byte (TTFB).
//!
//! Per-connection exit selection: edgetunnel documents that the
//! WebSocket path may carry `/proxyip=<host:port>` (or
//! `/?proxyip=<host:port>`), which takes precedence over the
//! deployment's PROXYIP environment variable. Whether the user's
//! deployed version supports it is decided by their field test;
//! the UI labels this. Without a proxyip path the exit is whatever
//! the Worker backend is configured with — the client cannot pick.
//!
//! Honesty: this measures one target site through the Worker's
//! current exit. It is a real end-to-end sample, not a guarantee for
//! other targets or times of day.

use crate::engine;
use crate::probe::{classify_io_error, tls_connector};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

pub const DEFAULT_E2E_TARGET: &str = "www.gstatic.com";

/// Request path for the steady-state HEAD. The default target uses
/// /generate_204 — the same lightweight endpoint V2rayN/Xray real
/// delay probes — instead of HEAD / on www.google.com, whose
/// redirect/header processing inflated every round trip (v0.7.2).
pub fn target_path(host: &str) -> &'static str {
    match host {
        "www.gstatic.com" | "www.google.com" | "connectivitycheck.gstatic.com" => "/generate_204",
        _ => "/",
    }
}

/// WebSocket path selecting a per-connection ProxyIP exit
/// (edgetunnel documented form). `None` = Worker default exit.
pub fn proxyip_path(proxyip: Option<(&str, u16)>) -> String {
    match proxyip {
        Some((host, port)) => format!("/proxyip={host}:{port}"),
        None => "/".to_string(),
    }
}

/// Parse a UUID string into 16 bytes (hyphens optional).
pub fn parse_uuid(raw: &str) -> Option<[u8; 16]> {
    let hex: String = raw.trim().chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// VLESS TCP request header: version, UUID, no addons, command=TCP,
/// port (BE), address type=domain, length, domain bytes.
pub fn vless_request(uuid: &[u8; 16], target_host: &str, target_port: u16) -> Vec<u8> {
    let mut v = Vec::with_capacity(1 + 16 + 1 + 1 + 2 + 1 + 1 + target_host.len());
    v.push(0); // version
    v.extend_from_slice(uuid);
    v.push(0); // addon length
    v.push(1); // command: TCP
    v.extend_from_slice(&target_port.to_be_bytes());
    v.push(2); // address type: domain
    v.push(target_host.len() as u8);
    v.extend_from_slice(target_host.as_bytes());
    v
}

/// One candidate combination to measure.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct E2eCandidate {
    pub entry_ip: String,
    pub entry_port: u16,
    pub colo: Option<String>,
    /// `host:port` of the ProxyIP to pin via WS path; None = the
    /// baseline combination: no ProxyIP specified (path `/`), i.e.
    /// whatever exit the Worker backend is configured with — direct
    /// Worker egress when no backend PROXYIP is set.
    pub proxyip: Option<String>,
    pub proxy_country: Option<String>,
    /// 0 = entry screening (default exit), 1 = entry x ProxyIP matrix.
    pub phase: u8,
    /// Entry-scan TCP median/p95 that qualified this candidate.
    #[serde(default)]
    pub entry_median_ms: Option<f64>,
    #[serde(default)]
    pub entry_p95_ms: Option<f64>,
    /// 0 = verified+dual+WS primary, higher = weaker qualification.
    /// Primary entries are guaranteed matrix slots when they connect,
    /// so cold-start noise cannot eliminate a 49ms dual-pass entry
    /// in favour of a 190ms far-colo entry (v0.7.1 field finding).
    #[serde(default = "default_priority_tier")]
    pub priority_tier: u8,
}

fn default_priority_tier() -> u8 {
    9
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct E2eParams {
    pub domain: String,
    pub uuid: String,
    pub target_host: String,
    pub target_port: u16,
    pub samples: usize,
    pub concurrency: usize,
}

/// Aggregated end-to-end measurement for one combination.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct E2eMeasurement {
    pub entry_ip: String,
    pub entry_port: u16,
    pub colo: Option<String>,
    pub proxyip: Option<String>,
    pub proxy_country: Option<String>,
    pub phase: u8,
    pub target_host: String,
    /// Cold-start samples: each builds TCP+TLS+WS+VLESS+inner TLS
    /// from scratch, so this is connection setup + first byte and
    /// is NOT comparable to a client's steady-state delay.
    pub samples_ms: Vec<f64>,
    pub median_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    /// Steady-state samples: repeated HEAD round trips inside the
    /// already-established tunnel + inner TLS. This is the ranking
    /// metric, same order of magnitude as V2rayN true-connection
    /// delay (v0.7.1).
    #[serde(default)]
    pub steady_samples_ms: Vec<f64>,
    #[serde(default)]
    pub steady_median_ms: Option<f64>,
    #[serde(default)]
    pub steady_p95_ms: Option<f64>,
    #[serde(default)]
    pub priority_tier: u8,
    pub ok_count: usize,
    pub attempts: usize,
    /// Median stage timings across successful samples (ms).
    pub tcp_ms: Option<f64>,
    pub tls_ms: Option<f64>,
    pub ws_ms: Option<f64>,
    pub inner_ms: Option<f64>,
    pub http_status: Option<u16>,
    pub error: Option<String>,
}

impl E2eMeasurement {
    fn failed(c: &E2eCandidate, target_host: &str, attempts: usize, error: String) -> Self {
        Self {
            entry_ip: c.entry_ip.clone(),
            entry_port: c.entry_port,
            colo: c.colo.clone(),
            proxyip: c.proxyip.clone(),
            proxy_country: c.proxy_country.clone(),
            phase: c.phase,
            target_host: target_host.to_string(),
            samples_ms: Vec::new(),
            median_ms: None,
            p95_ms: None,
            steady_samples_ms: Vec::new(),
            steady_median_ms: None,
            steady_p95_ms: None,
            priority_tier: c.priority_tier,
            ok_count: 0,
            attempts,
            tcp_ms: None,
            tls_ms: None,
            ws_ms: None,
            inner_ms: None,
            http_status: None,
            error: Some(error),
        }
    }

    /// Ranking metric: steady-state median, falling back to cold
    /// TTFB only for rows restored from pre-v0.7.1 databases.
    pub fn rank_ms(&self) -> Option<f64> {
        self.steady_median_ms.or(self.median_ms)
    }

    /// Success rate over cold-start attempts (0..=1).
    pub fn success_rate(&self) -> f64 {
        if self.attempts == 0 {
            0.0
        } else {
            self.ok_count as f64 / self.attempts as f64
        }
    }

    /// Ranking value with a success-rate penalty (v0.7.2): timeout
    /// samples never enter the median, but a combination that only
    /// connected 1/3 must not outrank a reliable one on that single
    /// lucky sample. Penalty: rate 1.0 -> x1, 2/3 -> x1.25,
    /// 1/3 -> x1.5, 0 -> x1.75.
    pub fn adjusted_rank_ms(&self) -> Option<f64> {
        self.rank_ms()
            .map(|ms| ms * (1.0 + 0.75 * (1.0 - self.success_rate())))
    }

    /// Dual gates on the steady-state metric (median <=130, p95 <300).
    pub fn steady_dual_pass(&self) -> bool {
        match (self.steady_median_ms, self.steady_p95_ms) {
            (Some(m), Some(p)) => engine::acceptance_pass(m, Some(p)),
            _ => false,
        }
    }

    pub fn exit_label(&self) -> String {
        match (&self.proxyip, &self.proxy_country) {
            (Some(p), Some(c)) => format!("{p} ({c})"),
            (Some(p), None) => p.clone(),
            (None, _) => "Worker直连基线（不指定ProxyIP）".to_string(),
        }
    }
}

struct SampleOk {
    total_ms: f64,
    steady_ms: Vec<f64>,
    tcp_ms: f64,
    tls_ms: f64,
    ws_ms: f64,
    inner_ms: f64,
    http_status: Option<u16>,
}

const STAGE_TIMEOUT: Duration = Duration::from_secs(6);
/// Steady-state HEAD round trips per established tunnel.
pub const STEADY_ROUNDS: usize = 5;

/// One HEAD request on an established inner TLS stream; returns the
/// HTTP status once response headers are complete. Leftover bytes
/// (should not occur for HEAD) are kept in `buf` for the next round.
async fn head_round_trip<S>(
    inner: &mut tokio_rustls::client::TlsStream<S>,
    host: &str,
    timeout: Duration,
    buf: &mut Vec<u8>,
) -> Result<Option<u16>, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let http = format!(
        "HEAD {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: RouteForgeRs\r\nConnection: keep-alive\r\n\r\n",
        target_path(host)
    );
    tokio::time::timeout(timeout, async {
        inner.write_all(http.as_bytes()).await?;
        inner.flush().await
    })
    .await
    .map_err(|_| "target:timeout".to_string())?
    .map_err(|e| classify_io_error("target-write", &e))?;
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
            let status = head.split_whitespace().nth(1).and_then(|v| v.parse().ok());
            buf.drain(..pos + 4);
            return Ok(status);
        }
        if buf.len() > 65536 {
            return Err("target:bad-response".to_string());
        }
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout(timeout, inner.read(&mut chunk))
            .await
            .map_err(|_| "target:timeout".to_string())?
            .map_err(|e| classify_io_error("target", &e))?;
        if n == 0 {
            return Err("target:closed".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

// ---------- WebSocket framing ----------

fn encode_frame(opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode);
    let mask_bit = if mask.is_some() { 0x80 } else { 0 };
    let len = payload.len();
    if len < 126 {
        out.push(mask_bit | len as u8);
    } else if len <= 0xffff {
        out.push(mask_bit | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(mask_bit | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    match mask {
        Some(key) => {
            out.extend_from_slice(&key);
            out.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
        }
        None => out.extend_from_slice(payload),
    }
    out
}

fn mask_key() -> [u8; 4] {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u32)
        .unwrap_or(0x5a5a5a5a);
    n.to_be_bytes()
}

/// Incremental WS frame reader over a TLS read half, seeded with any
/// bytes that arrived after the upgrade response headers.
struct FrameReader<R> {
    reader: R,
    buf: std::collections::VecDeque<u8>,
}

impl<R: tokio::io::AsyncRead + Unpin> FrameReader<R> {
    async fn read_exact(&mut self, n: usize) -> std::io::Result<Vec<u8>> {
        while self.buf.len() < n {
            let mut chunk = [0u8; 8192];
            let read = self.reader.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "ws closed",
                ));
            }
            self.buf.extend(&chunk[..read]);
        }
        Ok(self.buf.drain(..n).collect())
    }

    /// Next complete message: (opcode, payload). Fragmented data
    /// messages are reassembled; control frames return as-is.
    async fn next_message(&mut self) -> std::io::Result<(u8, Vec<u8>)> {
        let mut assembled: Vec<u8> = Vec::new();
        let mut assembled_opcode: Option<u8> = None;
        loop {
            let head = self.read_exact(2).await?;
            let fin = head[0] & 0x80 != 0;
            let opcode = head[0] & 0x0f;
            let masked = head[1] & 0x80 != 0;
            let mut len = (head[1] & 0x7f) as u64;
            if len == 126 {
                let b = self.read_exact(2).await?;
                len = u16::from_be_bytes([b[0], b[1]]) as u64;
            } else if len == 127 {
                let b = self.read_exact(8).await?;
                len = u64::from_be_bytes(b.try_into().unwrap());
            }
            if len > 4 * 1024 * 1024 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "ws frame too large",
                ));
            }
            let key = if masked {
                Some(self.read_exact(4).await?)
            } else {
                None
            };
            let mut payload = self.read_exact(len as usize).await?;
            if let Some(key) = key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= key[i % 4];
                }
            }
            match opcode {
                0x0 => {
                    // Continuation.
                    assembled.extend_from_slice(&payload);
                    if fin {
                        return Ok((assembled_opcode.unwrap_or(0x2), assembled));
                    }
                }
                0x1 | 0x2 => {
                    if fin {
                        return Ok((opcode, payload));
                    }
                    assembled_opcode = Some(opcode);
                    assembled = payload;
                }
                _ => return Ok((opcode, payload)),
            }
        }
    }
}

// ---------- one end-to-end sample ----------

async fn sample_once(
    connector: &TlsConnector,
    cand: &E2eCandidate,
    params: &E2eParams,
    uuid: &[u8; 16],
    timeout: Duration,
) -> Result<SampleOk, String> {
    let started = Instant::now();
    let ip: IpAddr = cand.entry_ip.parse().map_err(|_| "bad-ip".to_string())?;
    let addr = SocketAddr::new(ip, cand.entry_port);

    let tcp_started = Instant::now();
    let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr))
        .await
        .map_err(|_| "tcp:timeout".to_string())?
        .map_err(|e| classify_io_error("tcp", &e))?;
    let tcp_ms = tcp_started.elapsed().as_secs_f64() * 1000.0;
    let _ = tcp.set_nodelay(true);

    let tls_started = Instant::now();
    let server_name =
        ServerName::try_from(params.domain.clone()).map_err(|_| "tls:bad-host".to_string())?;
    let mut tls = tokio::time::timeout(timeout, connector.connect(server_name, tcp))
        .await
        .map_err(|_| "tls:timeout".to_string())?
        .map_err(|e| classify_io_error("tls", &e))?;
    let tls_ms = tls_started.elapsed().as_secs_f64() * 1000.0;

    // WebSocket upgrade, path optionally pinning the ProxyIP exit.
    let (proxy_host, proxy_port) = match &cand.proxyip {
        Some(p) => match p.rsplit_once(':') {
            Some((h, port)) => (Some(h.to_string()), port.parse::<u16>().ok()),
            None => (Some(p.clone()), Some(443)),
        },
        None => (None, None),
    };
    let path = proxyip_path(match (&proxy_host, proxy_port) {
        (Some(h), Some(port)) => Some((h.as_str(), port)),
        _ => None,
    });
    let ws_started = Instant::now();
    let upgrade = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nUser-Agent: RouteForgeRs\r\n\r\n",
        params.domain
    );
    tokio::time::timeout(timeout, async {
        tls.write_all(upgrade.as_bytes()).await?;
        tls.flush().await
    })
    .await
    .map_err(|_| "ws:timeout".to_string())?
    .map_err(|e| classify_io_error("ws-write", &e))?;
    let mut raw: Vec<u8> = Vec::new();
    let head_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if raw.len() > 16384 {
            return Err("ws:bad-response".to_string());
        }
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout(timeout, tls.read(&mut chunk))
            .await
            .map_err(|_| "ws:timeout".to_string())?
            .map_err(|e| classify_io_error("ws", &e))?;
        if n == 0 {
            return Err("ws:closed".to_string());
        }
        raw.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let status: Option<u16> = head.split_whitespace().nth(1).and_then(|s| s.parse().ok());
    match status {
        Some(101) => {}
        Some(code) => return Err(format!("ws:http-{code}")),
        None => return Err("ws:bad-response".to_string()),
    }
    let leftover: std::collections::VecDeque<u8> = raw[head_end..].iter().copied().collect();
    let ws_ms = ws_started.elapsed().as_secs_f64() * 1000.0;

    // VLESS request as the first WS binary frame.
    let inner_started = Instant::now();
    let request = vless_request(uuid, &params.target_host, params.target_port);
    let frame = encode_frame(0x2, &request, Some(mask_key()));
    tokio::time::timeout(timeout, async {
        tls.write_all(&frame).await?;
        tls.flush().await
    })
    .await
    .map_err(|_| "vless:timeout".to_string())?
    .map_err(|e| classify_io_error("vless-write", &e))?;

    // Pump WS frames <-> a duplex stream the inner TLS client rides.
    let (tls_read, tls_write) = tokio::io::split(tls);
    let writer: Arc<Mutex<WriteHalf<tokio_rustls::client::TlsStream<TcpStream>>>> =
        Arc::new(Mutex::new(tls_write));
    let (client_side, pump_side) = tokio::io::duplex(64 * 1024);
    let (mut pump_read, mut pump_write) = tokio::io::split(pump_side);

    let up_writer = writer.clone();
    let up = tokio::spawn(async move {
        let mut chunk = [0u8; 8192];
        loop {
            match pump_read.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let frame = encode_frame(0x2, &chunk[..n], Some(mask_key()));
                    let mut w = up_writer.lock().await;
                    if w.write_all(&frame).await.is_err() || w.flush().await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    let down_writer = writer.clone();
    let down = tokio::spawn(async move {
        let mut frames = FrameReader {
            reader: tls_read,
            buf: leftover,
        };
        // Strip the VLESS response header (version + addon length +
        // addons) from the head of the data stream.
        let mut header_left: Option<usize> = None;
        let mut header_buf: Vec<u8> = Vec::new();
        loop {
            match frames.next_message().await {
                Ok((0x1 | 0x2, payload)) => {
                    let mut data: &[u8] = &payload;
                    if header_left.is_none() {
                        header_buf.extend_from_slice(data);
                        if header_buf.len() < 2 {
                            continue;
                        }
                        let addon = header_buf[1] as usize;
                        if header_buf.len() < 2 + addon {
                            continue;
                        }
                        let rest = header_buf[2 + addon..].to_vec();
                        header_left = Some(0);
                        if !rest.is_empty() && pump_write.write_all(&rest).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    if pump_write.write_all(data).await.is_err() {
                        break;
                    }
                    let _ = &mut data;
                }
                Ok((0x9, payload)) => {
                    // Ping -> pong.
                    let frame = encode_frame(0xA, &payload, Some(mask_key()));
                    let mut w = down_writer.lock().await;
                    let _ = w.write_all(&frame).await;
                    let _ = w.flush().await;
                }
                Ok((0x8, _)) => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = pump_write.shutdown().await;
    });

    // Inner TLS to the target site, through Worker + exit.
    let inner_name = ServerName::try_from(params.target_host.clone())
        .map_err(|_| "inner-tls:bad-host".to_string())?;
    let inner = tokio::time::timeout(timeout, connector.connect(inner_name, client_side)).await;
    let mut inner = match inner {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            up.abort();
            down.abort();
            // A closed stream here usually means the Worker rejected
            // the VLESS request (wrong UUID / exit unreachable).
            return Err(classify_io_error("vless/inner-tls", &e));
        }
        Err(_) => {
            up.abort();
            down.abort();
            return Err("vless/inner-tls:timeout".to_string());
        }
    };

    // Cold-start TTFB: first HEAD response headers through the
    // freshly built tunnel. HEAD has no body, so the same inner
    // TLS connection stays reusable for steady-state round trips.
    let mut rx_buf: Vec<u8> = Vec::new();
    let http_status =
        match head_round_trip(&mut inner, &params.target_host, timeout, &mut rx_buf).await {
            Ok(code) => code,
            Err(e) => {
                up.abort();
                down.abort();
                return Err(e);
            }
        };
    let total_ms = started.elapsed().as_secs_f64() * 1000.0;
    let inner_ms = inner_started.elapsed().as_secs_f64() * 1000.0;
    // Steady state: repeated HEAD round trips inside the established
    // tunnel. No TCP/TLS/WS/VLESS setup is repaid, matching what a
    // client reports as current delay on a live node.
    // One uncounted warm-up round: the first reuse can still pay
    // Worker/target wake-up costs that are not steady state.
    let _ = head_round_trip(&mut inner, &params.target_host, timeout, &mut rx_buf).await;
    let mut steady_ms = Vec::new();
    for _ in 0..STEADY_ROUNDS {
        let t = Instant::now();
        match head_round_trip(&mut inner, &params.target_host, timeout, &mut rx_buf).await {
            Ok(_) => steady_ms.push(t.elapsed().as_secs_f64() * 1000.0),
            Err(_) => break,
        }
    }
    up.abort();
    down.abort();
    Ok(SampleOk {
        total_ms,
        steady_ms,
        tcp_ms,
        tls_ms,
        ws_ms,
        inner_ms,
        http_status,
    })
}

/// Measure one combination with repeated samples (sequential per
/// combination; concurrency across combinations is the caller's
/// semaphore). Never errors out: failures land in `error`.
pub async fn probe_e2e(cand: E2eCandidate, params: E2eParams) -> E2eMeasurement {
    probe_e2e_with(&tls_connector(), cand, params, STAGE_TIMEOUT).await
}

async fn probe_e2e_with(
    connector: &TlsConnector,
    cand: E2eCandidate,
    params: E2eParams,
    timeout: Duration,
) -> E2eMeasurement {
    let attempts = params.samples.max(1);
    let Some(uuid) = parse_uuid(&params.uuid) else {
        return E2eMeasurement::failed(&cand, &params.target_host, attempts, "uuid:invalid".into());
    };
    let mut totals = Vec::new();
    let mut steady = Vec::new();
    let mut tcps = Vec::new();
    let mut tlss = Vec::new();
    let mut wss = Vec::new();
    let mut inners = Vec::new();
    let mut http_status = None;
    let mut last_error: Option<String> = None;
    for _ in 0..attempts {
        match sample_once(connector, &cand, &params, &uuid, timeout).await {
            Ok(s) => {
                totals.push(s.total_ms);
                steady.extend(s.steady_ms);
                tcps.push(s.tcp_ms);
                tlss.push(s.tls_ms);
                wss.push(s.ws_ms);
                inners.push(s.inner_ms);
                http_status = s.http_status.or(http_status);
            }
            Err(e) => last_error = Some(e),
        }
    }
    if totals.is_empty() {
        return E2eMeasurement::failed(
            &cand,
            &params.target_host,
            attempts,
            last_error.unwrap_or_else(|| "e2e:failed".to_string()),
        );
    }
    E2eMeasurement {
        entry_ip: cand.entry_ip.clone(),
        entry_port: cand.entry_port,
        colo: cand.colo.clone(),
        proxyip: cand.proxyip.clone(),
        proxy_country: cand.proxy_country.clone(),
        phase: cand.phase,
        target_host: params.target_host.clone(),
        median_ms: engine::median(&totals),
        p95_ms: engine::p95(&totals),
        steady_median_ms: engine::median(&steady),
        steady_p95_ms: engine::p95(&steady),
        steady_samples_ms: steady,
        priority_tier: cand.priority_tier,
        ok_count: totals.len(),
        attempts,
        samples_ms: totals,
        tcp_ms: engine::median(&tcps),
        tls_ms: engine::median(&tlss),
        ws_ms: engine::median(&wss),
        inner_ms: engine::median(&inners),
        http_status,
        error: if last_error.is_some() {
            last_error
        } else {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxyip_path_forms() {
        assert_eq!(proxyip_path(None), "/");
        assert_eq!(
            proxyip_path(Some(("proxyip.sg.example.net", 443))),
            "/proxyip=proxyip.sg.example.net:443"
        );
        assert_eq!(
            proxyip_path(Some(("203.0.113.7", 8443))),
            "/proxyip=203.0.113.7:8443"
        );
    }

    #[test]
    fn baseline_exit_label_is_explicit() {
        let m = E2eMeasurement {
            entry_ip: "192.0.2.1".into(),
            entry_port: 443,
            colo: Some("HKG".into()),
            proxyip: None,
            proxy_country: None,
            phase: 1,
            target_host: "www.google.com".into(),
            samples_ms: vec![1590.0],
            median_ms: Some(1590.0),
            p95_ms: Some(1590.0),
            steady_samples_ms: vec![216.0],
            steady_median_ms: Some(216.0),
            steady_p95_ms: Some(216.0),
            priority_tier: 0,
            ok_count: 1,
            attempts: 1,
            tcp_ms: None,
            tls_ms: None,
            ws_ms: None,
            inner_ms: None,
            http_status: Some(200),
            error: None,
        };
        assert_eq!(m.exit_label(), "Worker直连基线（不指定ProxyIP）");
        assert_eq!(proxyip_path(None), "/");
    }

    #[test]
    fn uuid_parse_and_vless_header() {
        let uuid = parse_uuid("00000000-0000-4000-8000-000000000001").unwrap();
        assert_eq!(uuid[15], 1);
        assert!(parse_uuid("not-a-uuid").is_none());
        let req = vless_request(&uuid, "www.google.com", 443);
        assert_eq!(req[0], 0);
        assert_eq!(&req[1..17], &uuid);
        assert_eq!(req[17], 0); // addon len
        assert_eq!(req[18], 1); // TCP
        assert_eq!(u16::from_be_bytes([req[19], req[20]]), 443);
        assert_eq!(req[21], 2); // domain
        assert_eq!(req[22] as usize, "www.google.com".len());
        assert_eq!(&req[23..], b"www.google.com");
    }

    #[test]
    fn ws_frame_mask_roundtrip_shapes() {
        let frame = encode_frame(0x2, b"hello", Some([1, 2, 3, 4]));
        assert_eq!(frame[0], 0x82);
        assert_eq!(frame[1], 0x80 | 5);
        let payload: Vec<u8> = frame[6..]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ [1u8, 2, 3, 4][i % 4])
            .collect();
        assert_eq!(payload, b"hello");
        let big = encode_frame(0x2, &vec![7u8; 300], None);
        assert_eq!(big[1], 126);
        assert_eq!(u16::from_be_bytes([big[2], big[3]]), 300);
    }

    // ---- local mock WS+VLESS server (testbed) ----

    #[derive(Clone, Copy, PartialEq)]
    enum MockMode {
        Good,
        WsReject,
        TargetHang,
        /// Fixed 50ms server-side delay per HEAD response: the
        /// probe's own overhead must stay negligible against it.
        Delay50,
    }

    struct MockServer {
        port: u16,
        connector: TlsConnector,
        seen_path: Arc<Mutex<String>>,
    }

    async fn start_mock(mode: MockMode, expected_uuid: [u8; 16]) -> MockServer {
        use tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer;
        let cert = rcgen::generate_simple_self_signed(vec![
            "node.example.com".to_string(),
            "www.google.com".to_string(),
        ])
        .unwrap();
        let cert_der = cert.cert.der().clone();
        let key_der = PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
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
        let mut roots = tokio_rustls::rustls::RootCertStore::empty();
        roots.add(cert_der).unwrap();
        let connector = crate::probe::connector_with_roots(roots);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_path = Arc::new(Mutex::new(String::new()));
        let seen = seen_path.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let seen = seen.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    // Read upgrade request headers.
                    let mut raw: Vec<u8> = Vec::new();
                    let head_end = loop {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                        let mut chunk = [0u8; 4096];
                        match tls.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                    if let Some(path) = head.split_whitespace().nth(1) {
                        *seen.lock().await = path.to_string();
                    }
                    if mode == MockMode::WsReject {
                        let _ = tls
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let _ = tls
                        .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n")
                        .await;
                    let leftover: std::collections::VecDeque<u8> =
                        raw[head_end..].iter().copied().collect();
                    let (tls_read, tls_write) = tokio::io::split(tls);
                    let writer = Arc::new(Mutex::new(tls_write));
                    let (inner_side, pump_side) = tokio::io::duplex(64 * 1024);
                    let (mut pump_read, mut pump_write) = tokio::io::split(pump_side);
                    // Frames -> duplex, validating the VLESS header.
                    let down = tokio::spawn(async move {
                        let mut frames = FrameReader {
                            reader: tls_read,
                            buf: leftover,
                        };
                        let mut vless_done = false;
                        loop {
                            match frames.next_message().await {
                                Ok((0x1 | 0x2, payload)) => {
                                    if !vless_done {
                                        vless_done = true;
                                        if payload.len() < 23
                                            || payload[0] != 0
                                            || payload[1..17] != expected_uuid
                                        {
                                            // Wrong UUID: drop like a Worker would.
                                            return;
                                        }
                                        continue;
                                    }
                                    if pump_write.write_all(&payload).await.is_err() {
                                        return;
                                    }
                                }
                                Ok((0x8, _)) => return,
                                Ok(_) => {}
                                Err(_) => return,
                            }
                        }
                    });
                    // Duplex -> frames, with VLESS response header first.
                    let up_writer = writer.clone();
                    let up = tokio::spawn(async move {
                        let mut first = true;
                        let mut chunk = [0u8; 8192];
                        loop {
                            match pump_read.read(&mut chunk).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    let mut payload = Vec::new();
                                    if first {
                                        payload.extend_from_slice(&[0u8, 0u8]);
                                        first = false;
                                    }
                                    payload.extend_from_slice(&chunk[..n]);
                                    let frame = encode_frame(0x2, &payload, None);
                                    let mut w = up_writer.lock().await;
                                    if w.write_all(&frame).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                    // Inner TLS + HTTP target.
                    if let Ok(mut inner) = acceptor.accept(inner_side).await {
                        // Answer repeated HEADs on the same connection
                        // (cold TTFB + steady-state rounds).
                        let mut pending: Vec<u8> = Vec::new();
                        loop {
                            if let Some(pos) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                                pending.drain(..pos + 4);
                                if mode == MockMode::Delay50 {
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                }
                                if mode == MockMode::TargetHang {
                                    tokio::time::sleep(Duration::from_secs(3)).await;
                                    break;
                                }
                                if inner
                                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n")
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                                let _ = inner.flush().await;
                                continue;
                            }
                            let mut buf = [0u8; 4096];
                            match inner.read(&mut buf).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => pending.extend_from_slice(&buf[..n]),
                            }
                        }
                    }
                    down.abort();
                    up.abort();
                });
            }
        });
        MockServer {
            port,
            connector,
            seen_path,
        }
    }

    fn mock_params(uuid: &str) -> E2eParams {
        E2eParams {
            domain: "node.example.com".to_string(),
            uuid: uuid.to_string(),
            target_host: "www.google.com".to_string(),
            target_port: 443,
            samples: 2,
            concurrency: 4,
        }
    }

    fn mock_cand(port: u16, proxyip: Option<String>) -> E2eCandidate {
        E2eCandidate {
            entry_ip: "127.0.0.1".to_string(),
            entry_port: port,
            colo: Some("HKG".to_string()),
            proxyip,
            proxy_country: Some("SG".to_string()),
            phase: 1,
            entry_median_ms: Some(49.0),
            entry_p95_ms: Some(50.0),
            priority_tier: 0,
        }
    }

    #[tokio::test]
    async fn mock_e2e_good_with_proxyip_path() {
        let uuid = "00000000-0000-4000-8000-000000000001";
        let server = start_mock(MockMode::Good, parse_uuid(uuid).unwrap()).await;
        let m = probe_e2e_with(
            &server.connector,
            mock_cand(server.port, Some("proxyip.sg.example.net:443".to_string())),
            mock_params(uuid),
            Duration::from_millis(800),
        )
        .await;
        assert_eq!(m.ok_count, 2, "error: {:?}", m.error);
        assert!(m.median_ms.is_some());
        // 2 cold connections x STEADY_ROUNDS steady HEADs each.
        assert_eq!(m.steady_samples_ms.len(), 2 * STEADY_ROUNDS);
        assert!(m.steady_median_ms.is_some() && m.steady_p95_ms.is_some());
        assert_eq!(m.rank_ms(), m.steady_median_ms);
        assert_eq!(m.http_status, Some(200));
        assert!(m.tcp_ms.is_some() && m.ws_ms.is_some() && m.inner_ms.is_some());
        assert_eq!(
            *server.seen_path.lock().await,
            "/proxyip=proxyip.sg.example.net:443"
        );
    }

    #[test]
    fn adjusted_rank_penalizes_low_success_rate() {
        let mut m = E2eMeasurement::failed(&mock_cand(443, None), "www.gstatic.com", 3, "x".into());
        m.steady_median_ms = Some(200.0);
        m.ok_count = 3;
        assert_eq!(m.adjusted_rank_ms(), Some(200.0));
        m.ok_count = 2;
        assert_eq!(m.adjusted_rank_ms(), Some(250.0));
        m.ok_count = 1;
        assert_eq!(m.adjusted_rank_ms(), Some(300.0));
        assert_eq!(target_path("www.gstatic.com"), "/generate_204");
        assert_eq!(target_path("example.com"), "/");
    }

    #[tokio::test]
    async fn mock_e2e_probe_overhead_negligible_vs_50ms_delay() {
        let uuid = "00000000-0000-4000-8000-000000000001";
        let server = start_mock(MockMode::Delay50, parse_uuid(uuid).unwrap()).await;
        let mut params = mock_params(uuid);
        params.samples = 1;
        let m = probe_e2e_with(
            &server.connector,
            mock_cand(server.port, None),
            params,
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(m.ok_count, 1, "error: {:?}", m.error);
        let median = m.steady_median_ms.expect("steady median");
        assert!(
            (45.0..=90.0).contains(&median),
            "steady median {median}ms vs injected 50ms: probe overhead too high"
        );
    }

    #[tokio::test]
    async fn mock_e2e_wrong_uuid_and_ws_reject_and_target_timeout() {
        let good_uuid = "00000000-0000-4000-8000-000000000001";
        let server = start_mock(MockMode::Good, parse_uuid(good_uuid).unwrap()).await;
        let m = probe_e2e_with(
            &server.connector,
            mock_cand(server.port, None),
            mock_params("00000000-0000-4000-8000-000000000002"),
            Duration::from_millis(800),
        )
        .await;
        assert_eq!(m.ok_count, 0);
        assert!(
            m.error.as_deref().unwrap_or("").contains("vless"),
            "error: {:?}",
            m.error
        );

        let server = start_mock(MockMode::WsReject, parse_uuid(good_uuid).unwrap()).await;
        let m = probe_e2e_with(
            &server.connector,
            mock_cand(server.port, None),
            mock_params(good_uuid),
            Duration::from_millis(800),
        )
        .await;
        assert_eq!(m.ok_count, 0);
        assert_eq!(m.error.as_deref(), Some("ws:http-403"));

        let server = start_mock(MockMode::TargetHang, parse_uuid(good_uuid).unwrap()).await;
        let mut params = mock_params(good_uuid);
        params.samples = 1;
        let m = probe_e2e_with(
            &server.connector,
            mock_cand(server.port, None),
            params,
            Duration::from_millis(500),
        )
        .await;
        assert_eq!(m.ok_count, 0);
        assert_eq!(m.error.as_deref(), Some("target:timeout"));
    }
}
