//! Exit evaluation (G3): ProxyIP candidates, target-site latency matrix,
//! and egress identification.
//!
//! Mechanism (verified from edgetunnel docs, 2026-12-26): a ProxyIP is a
//! reverse-proxy endpoint that forwards TLS connections by SNI to
//! Cloudflare-hosted sites. Connecting to the ProxyIP with
//! SNI = target host therefore probes the path
//! user -> ProxyIP -> target, and connecting with
//! SNI = www.cloudflare.com to `/cdn-cgi/trace` reveals the egress IP /
//! country (`ip=` / `loc=` fields) as seen by Cloudflare. Targets that
//! are not Cloudflare-hosted may fail through a ProxyIP; that is recorded
//! honestly per target, never papered over.

use crate::engine;
use crate::probe::{https_get_via_ip, https_probe_timing, parse_trace_field};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;

pub const DEFAULT_TARGETS: &str = "claude.ai,chatgpt.com,www.google.com,github.com";

/// Public ProxyIP domains documented by the edgetunnel community
/// (cmliu-maintained regional pools). Reachability could not be verified
/// from the build machine (its egress is intercepted), so the UI labels
/// these as unverified public sources; the first local run verifies them
/// and failures are shown per candidate. Fully editable in settings.
pub const DEFAULT_EXIT_SOURCES: &str = "\
proxyip.sg.cmliussss.net:443#SG
proxyip.jp.cmliussss.net:443#JP
proxyip.kr.cmliussss.net:443#KR
proxyip.hk.cmliussss.net:443#HK
proxyip.us.cmliussss.net:443#US
proxyip.de.cmliussss.net:443#DE
proxyip.cmliussss.net:443#GLOBAL";

const TCP_TIMEOUT: Duration = Duration::from_millis(1500);
const TARGET_ATTEMPTS: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExitCandidate {
    pub host: String,
    pub port: u16,
    pub label: String,
    pub country_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetLatency {
    pub host: String,
    pub median_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub ok_count: usize,
    pub attempts: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitMeasurement {
    pub host: String,
    pub port: u16,
    pub label: String,
    pub country_hint: Option<String>,
    pub tcp_median_ms: Option<f64>,
    pub tcp_p95_ms: Option<f64>,
    pub targets: Vec<TargetLatency>,
    pub exit_ip: Option<String>,
    pub exit_country: Option<String>,
    pub colo: Option<String>,
    pub score: Option<f64>,
    pub fine_done: bool,
    pub error: Option<String>,
}

impl ExitMeasurement {
    fn from_candidate(c: &ExitCandidate) -> Self {
        Self {
            host: c.host.clone(),
            port: c.port,
            label: c.label.clone(),
            country_hint: c.country_hint.clone(),
            tcp_median_ms: None,
            tcp_p95_ms: None,
            targets: Vec::new(),
            exit_ip: None,
            exit_country: None,
            colo: None,
            score: None,
            fine_done: false,
            error: None,
        }
    }

    pub fn country(&self) -> Option<&str> {
        self.exit_country
            .as_deref()
            .or(self.country_hint.as_deref())
    }

    /// Locally measured target latency: median of the per-target
    /// medians. Display/diagnostic only since v0.6.8 — this measures
    /// user -> ProxyIP -> target from the local broadband path, NOT
    /// the Worker -> ProxyIP leg of the real route, so it never
    /// enters combination estimates or exit scoring magnitudes.
    pub fn target_median_ms(&self) -> Option<f64> {
        let vals: Vec<f64> = self.targets.iter().filter_map(|t| t.median_ms).collect();
        engine::median(&vals)
    }

    pub fn success_rate(&self) -> f64 {
        if self.targets.is_empty() {
            return 0.0;
        }
        let ok = self
            .targets
            .iter()
            .filter(|t| t.median_ms.is_some())
            .count();
        ok as f64 / self.targets.len() as f64
    }

    pub fn recompute_score(&mut self) {
        self.score = Some(engine::exit_score(
            self.tcp_median_ms,
            self.target_median_ms(),
            self.success_rate(),
            self.country(),
        ));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitScanParams {
    pub sources_text: String,
    pub source_urls: String,
    pub targets: Vec<String>,
    pub concurrency: usize,
    pub fine_count: usize,
}

impl Default for ExitScanParams {
    fn default() -> Self {
        Self {
            sources_text: DEFAULT_EXIT_SOURCES.to_string(),
            source_urls: String::new(),
            targets: parse_targets(DEFAULT_TARGETS),
            concurrency: 50,
            fine_count: 20,
        }
    }
}

impl ExitScanParams {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

pub fn parse_targets(text: &str) -> Vec<String> {
    text.split([',', '\n', ';', ' '])
        .map(crate::probe::normalize_host)
        .filter(|t| !t.is_empty())
        .collect()
}

fn country_from_label(label: &str, host: &str) -> Option<String> {
    let l = label.trim().to_ascii_uppercase();
    if l.len() == 2 && l.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(l);
    }
    // proxyip.sg.example.net -> SG
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() >= 3 && parts[0].eq_ignore_ascii_case("proxyip") {
        let cc = parts[1].to_ascii_uppercase();
        if cc.len() == 2 && cc.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(cc);
        }
    }
    None
}

/// Parse ProxyIP source text: one `host[:port][#label]` per line (commas
/// also separate entries). Duplicates removed, order preserved.
pub fn parse_exit_sources(text: &str) -> Vec<ExitCandidate> {
    let mut out: Vec<ExitCandidate> = Vec::new();
    for raw in text.split(['\n', ',', ';']) {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let (addr, label) = match line.split_once('#') {
            Some((a, l)) => (a.trim(), l.trim().to_string()),
            None => (line, String::new()),
        };
        // Split host:port, tolerating [ipv6]:port.
        let (host, port) = if let Some(rest) = addr.strip_prefix('[') {
            match rest.split_once(']') {
                Some((h, tail)) => {
                    let p = tail
                        .strip_prefix(':')
                        .and_then(|v| v.parse::<u16>().ok())
                        .unwrap_or(443);
                    (h.to_string(), p)
                }
                None => continue,
            }
        } else if let Some((h, p)) = addr.rsplit_once(':') {
            match p.parse::<u16>() {
                Ok(port) => (h.trim().to_string(), port),
                Err(_) => (addr.to_string(), 443),
            }
        } else {
            (addr.to_string(), 443)
        };
        if host.is_empty() || host.contains(char::is_whitespace) {
            continue;
        }
        let country_hint = country_from_label(&label, &host);
        let cand = ExitCandidate {
            host,
            port,
            label,
            country_hint,
        };
        if !out
            .iter()
            .any(|c: &ExitCandidate| c.host == cand.host && c.port == cand.port)
        {
            out.push(cand);
        }
    }
    out
}

/// Fetch a remote source list (https URL) as text.
pub async fn fetch_source_url(url: &str) -> Result<String, String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "source-url:only-https".to_string())?;
    let (host_port, path) = match rest.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(443)),
        None => (host_port.to_string(), 443),
    };
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("dns:{}", e.kind()))?
        .collect();
    let mut last = "dns:empty".to_string();
    for addr in addrs {
        match https_get_via_ip(addr.ip(), port, &host, &path, 1_048_576).await {
            Ok((200, body, _)) => return Ok(String::from_utf8_lossy(&body).into_owned()),
            Ok((status, _, _)) => last = format!("http:status-{status}"),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn resolve_first(host: &str, port: u16) -> Result<IpAddr, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip);
    }
    let mut addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("dns:{}", e.kind()))?;
    addrs
        .next()
        .map(|a| a.ip())
        .ok_or_else(|| "dns:empty".to_string())
}

/// Coarse probe: 3 TCP connects to the ProxyIP endpoint.
pub async fn probe_exit_coarse(candidate: ExitCandidate) -> ExitMeasurement {
    let mut m = ExitMeasurement::from_candidate(&candidate);
    let ip = match resolve_first(&candidate.host, candidate.port).await {
        Ok(ip) => ip,
        Err(e) => {
            m.error = Some(e);
            m.recompute_score();
            return m;
        }
    };
    let addr = SocketAddr::new(ip, candidate.port);
    let mut samples = Vec::new();
    let mut last_err = None;
    for _ in 0..3 {
        let started = Instant::now();
        match tokio::time::timeout(TCP_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(_)) => samples.push(started.elapsed().as_secs_f64() * 1000.0),
            Ok(Err(e)) => last_err = Some(format!("tcp:{}", e.kind())),
            Err(_) => last_err = Some("tcp:timeout".to_string()),
        }
    }
    if samples.is_empty() {
        m.error = last_err;
    } else {
        m.tcp_median_ms = engine::median(&samples);
        m.tcp_p95_ms = engine::p95(&samples);
    }
    m.recompute_score();
    m
}

/// Fine probe: egress trace + per-target latency matrix through the
/// ProxyIP (SNI = target host). Partial failures keep what succeeded.
pub async fn probe_exit_fine(mut m: ExitMeasurement, targets: &[String]) -> ExitMeasurement {
    m.fine_done = true;
    let ip = match resolve_first(&m.host, m.port).await {
        Ok(ip) => ip,
        Err(e) => {
            m.error = Some(e);
            m.recompute_score();
            return m;
        }
    };
    // Egress identification via Cloudflare trace through the ProxyIP.
    match https_get_via_ip(ip, m.port, "www.cloudflare.com", "/cdn-cgi/trace", 65536).await {
        Ok((200, body, _)) => {
            let text = String::from_utf8_lossy(&body);
            m.exit_ip = parse_trace_field(&text, "ip");
            m.exit_country = parse_trace_field(&text, "loc");
            m.colo = parse_trace_field(&text, "colo");
        }
        Ok((status, _, _)) => {
            if m.error.is_none() {
                m.error = Some(format!("trace:http-{status}"));
            }
        }
        Err(e) => {
            if m.error.is_none() {
                m.error = Some(format!("trace:{e}"));
            }
        }
    }
    // Target matrix.
    let mut rows = Vec::with_capacity(targets.len());
    for target in targets {
        let mut samples = Vec::new();
        let mut last_err = None;
        for _ in 0..TARGET_ATTEMPTS {
            match https_probe_timing(ip, m.port, target).await {
                Ok(total_ms) => samples.push(total_ms),
                Err(e) => last_err = Some(e),
            }
        }
        rows.push(TargetLatency {
            host: target.clone(),
            median_ms: engine::median(&samples),
            p95_ms: engine::p95(&samples),
            ok_count: samples.len(),
            attempts: TARGET_ATTEMPTS,
            error: if samples.is_empty() { last_err } else { None },
        });
    }
    m.targets = rows;
    m.recompute_score();
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sources_dedupes_and_hints_country() {
        let text = "\
proxyip.sg.cmliussss.net:443#SG
proxyip.jp.cmliussss.net#JP
proxyip.sg.cmliussss.net:443#SG
192.0.2.10:8443#HK
example.com
[2001:db8::1]:2053#US
junk line with spaces
";
        let v = parse_exit_sources(text);
        assert_eq!(v.len(), 5);
        assert_eq!(v[0].country_hint.as_deref(), Some("SG"));
        assert_eq!(v[1].port, 443);
        assert_eq!(v[1].country_hint.as_deref(), Some("JP"));
        assert_eq!(v[2].country_hint.as_deref(), Some("HK"));
        assert_eq!(v[3].host, "example.com");
        assert_eq!(v[4].host, "2001:db8::1");
        assert_eq!(v[4].port, 2053);
        assert_eq!(parse_exit_sources(DEFAULT_EXIT_SOURCES).len(), 7);
    }

    #[test]
    fn parse_targets_list() {
        assert_eq!(
            parse_targets("claude.ai, chatgpt.com\nwww.google.com"),
            vec!["claude.ai", "chatgpt.com", "www.google.com"]
        );
    }

    #[test]
    fn target_median_is_median_of_medians() {
        // Field case: targets 90/110/1286/2820ms. Old mean = 1076ms;
        // median-of-medians = 698ms, and with TCP+TLS-only timing the
        // per-target values themselves drop (no HTTP TTFB).
        let mut m = ExitMeasurement::from_candidate(&ExitCandidate {
            host: "proxyip.sg.example".into(),
            port: 443,
            label: "SG".into(),
            country_hint: Some("SG".into()),
        });
        m.targets = [90.0, 110.0, 1286.0, 2820.0]
            .iter()
            .map(|v| TargetLatency {
                host: "t.example".into(),
                median_ms: Some(*v),
                p95_ms: None,
                ok_count: 3,
                attempts: 3,
                error: None,
            })
            .collect();
        assert_eq!(m.target_median_ms(), Some(698.0));
        m.targets[3].median_ms = None; // failed target excluded
        assert_eq!(m.target_median_ms(), Some(110.0));
    }

    #[tokio::test]
    async fn coarse_probe_against_local_listener() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let _ = listener.accept().await;
            }
        });
        let m = probe_exit_coarse(ExitCandidate {
            host: "127.0.0.1".into(),
            port,
            label: "SG".into(),
            country_hint: Some("SG".into()),
        })
        .await;
        assert!(m.tcp_median_ms.is_some());
        assert!(m.score.is_some());
    }
}
