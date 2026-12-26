//! Local mock testbed (v0.6.4): simulated Cloudflare-edge /
//! edgetunnel fault modes on 127.0.0.1, exercised through the exact
//! production fine-probe path (`probe_fine_with`) with an injected
//! connector (trusts the mock cert) and short timeouts.
//!
//! Why: the dev machine's egress is intercepted, so real edge IPs
//! cannot be probed here; before this testbed every probe/export
//! bug was found by the user on his own network. These tests catch
//! classification / scoring / export-filter regressions offline.
//!
//! Honesty note: a mock is NOT a real-link measurement. It proves
//! the code reacts correctly to each fault shape; it says nothing
//! about any real entry's latency or reachability. Field acceptance
//! remains the user's local scan (median <=130ms, p95 <300ms).

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const HOST: &str = "node.example.com";
const SHORT: Duration = Duration::from_millis(400);

/// Fault shapes a real entry can present for a given domain SNI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behavior {
    /// Healthy entry: trace with colo, WS upgrade 101.
    Good,
    /// Trace fine, websocket forcibly closed (the 2026-12-26 field
    /// failure: exported nodes all died in V2rayN).
    WsClosed,
    /// Trace fine, WS upgrade answered with a plain HTTP error.
    WsHttp403,
    /// Trace 200 but no colo field; WS works.
    TraceNoColo,
    /// Trace answers HTTP 500; WS works.
    TraceHttp500,
    /// Everything works but responses are slow.
    Slow,
    /// Accepts TCP, then hangs: TLS handshake never completes.
    TlsHang,
    /// Answers the ClientHello with plain HTTP garbage, then drops
    /// (reset/invalid-data class failure at the TLS stage).
    TlsGarbage,
}

struct MockEdge {
    port: u16,
    connector: TlsConnector,
    connections: Arc<AtomicUsize>,
}

async fn start_mock(behavior: Behavior) -> MockEdge {
    let cert = rcgen::generate_simple_self_signed(vec![HOST.to_string()]).unwrap();
    let cert_der = cert.cert.der().clone();
    let key_der =
        tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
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
    let connections = Arc::new(AtomicUsize::new(0));
    let counter = connections.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut tcp, _)) = listener.accept().await else {
                break;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                match behavior {
                    Behavior::TlsHang => {
                        // Hold the socket open, never speak TLS.
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        drop(tcp);
                    }
                    Behavior::TlsGarbage => {
                        let mut buf = [0u8; 1024];
                        let _ = tcp.read(&mut buf).await;
                        let _ = tcp
                            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        let _ = tcp.shutdown().await;
                    }
                    _ => {
                        let Ok(mut tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        let mut buf = vec![0u8; 4096];
                        let Ok(n) = tls.read(&mut buf).await else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]).to_string();
                        let is_ws = req.to_ascii_lowercase().contains("upgrade: websocket");
                        if behavior == Behavior::Slow {
                            tokio::time::sleep(Duration::from_millis(180)).await;
                        }
                        if is_ws {
                            match behavior {
                                Behavior::WsClosed => {
                                    // Forcible close mid-handshake.
                                    let _ = tls.shutdown().await;
                                    return;
                                }
                                Behavior::WsHttp403 => {
                                    let _ = tls
                                        .write_all(
                                            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                        )
                                        .await;
                                }
                                _ => {
                                    let _ = tls
                                        .write_all(
                                            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n",
                                        )
                                        .await;
                                }
                            }
                        } else if req.contains("/cdn-cgi/trace") {
                            let (status, body) = match behavior {
                                Behavior::TraceNoColo => {
                                    ("200 OK", "fl=1\nh=node.example.com\nloc=SG\n".to_string())
                                }
                                Behavior::TraceHttp500 => {
                                    ("500 Internal Server Error", "boom".to_string())
                                }
                                _ => (
                                    "200 OK",
                                    "fl=1\nh=node.example.com\ncolo=SIN\nloc=SG\n".to_string(),
                                ),
                            };
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = tls.write_all(resp.as_bytes()).await;
                        } else {
                            let body = "ok";
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = tls.write_all(resp.as_bytes()).await;
                        }
                        let _ = tls.flush().await;
                        let _ = tls.shutdown().await;
                    }
                }
            });
        }
    });
    let mut roots = RootCertStore::empty();
    roots.add(cert_der).unwrap();
    MockEdge {
        port,
        connector: connector_with_roots(roots),
        connections,
    }
}

/// A coarse-screen winner ready for fine probing: fast, dual-gate
/// passing TCP numbers, so only the fine-probe outcome varies.
fn candidate(port: u16) -> EntryMeasurement {
    EntryMeasurement {
        ip: "127.0.0.1".to_string(),
        port,
        tcp_samples_ms: vec![48.0, 50.0, 52.0],
        sample_errors: vec![None, None, None],
        tcp_median_ms: Some(50.0),
        tcp_p95_ms: Some(52.0),
        jitter_ms: Some(2.0),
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
    }
}

async fn run_fine(behavior: Behavior) -> (EntryMeasurement, Arc<AtomicUsize>) {
    let mock = start_mock(behavior).await;
    let m = probe_fine_with(
        &mock.connector,
        candidate(mock.port),
        HOST,
        SHORT,
        false, // download leg is covered by the existing TLS mock test
        &[],   // alt-port retest has its own two-mock test below
    )
    .await;
    (m, mock.connections)
}

#[tokio::test]
async fn good_entry_verified_ws_ok_export_primary() {
    let (m, _) = run_fine(Behavior::Good).await;
    assert!(m.verified(), "error={:?}", m.error);
    assert_eq!(m.colo.as_deref(), Some("SIN"));
    assert_eq!(m.ws_ok, Some(true), "ws_error={:?}", m.ws_error);
    assert!(m.acceptance_pass());
    assert!(m.export_primary(true));
    assert!(m.export_primary(false));
}

#[tokio::test]
async fn ws_forcibly_closed_demoted_from_primary_export() {
    // The exact field failure: trace passes, websocket is closed.
    let (m, _) = run_fine(Behavior::WsClosed).await;
    assert!(m.verified(), "trace leg still passes: {:?}", m.error);
    assert_eq!(m.ws_ok, Some(false));
    let err = m.ws_error.clone().unwrap_or_default();
    assert!(
        err.starts_with("ws:") || err.starts_with("ws-"),
        "ws failure classified, got {err}"
    );
    // Another entry proved WS works on this host -> this one is out
    // of the primary export group despite passing both latency gates.
    assert!(!m.export_primary(true));
    // Scoring: WS-broken verified entry loses to WS-proven twin.
    let (good, _) = run_fine(Behavior::Good).await;
    assert!(
        good.score.unwrap() > m.score.unwrap() + 10.0,
        "good {:?} vs ws-closed {:?}",
        good.score,
        m.score
    );
}

#[tokio::test]
async fn ws_http_error_classified_and_demoted() {
    let (m, _) = run_fine(Behavior::WsHttp403).await;
    assert!(m.verified());
    assert_eq!(m.ws_ok, Some(false));
    assert_eq!(m.ws_error.as_deref(), Some("ws:http-403"));
    assert!(!m.export_primary(true));
}

#[tokio::test]
async fn trace_without_colo_still_verified_with_reason() {
    let (m, _) = run_fine(Behavior::TraceNoColo).await;
    assert!(m.verified());
    assert_eq!(m.colo, None);
    assert_eq!(m.error.as_deref(), Some("trace:no-colo"));
    assert_eq!(m.ws_ok, Some(true));
    assert!(m.export_primary(true));
}

#[tokio::test]
async fn trace_http_500_verified_but_reason_kept() {
    let (m, _) = run_fine(Behavior::TraceHttp500).await;
    // Any HTTP response proves the TLS+HTTP path for this SNI.
    assert!(m.verified());
    assert_eq!(m.error.as_deref(), Some("trace:http-500"));
    assert_eq!(m.ws_ok, Some(true));
}

#[tokio::test]
async fn slow_entry_still_verified_within_timeout() {
    let started = Instant::now();
    let (m, _) = run_fine(Behavior::Slow).await;
    assert!(m.verified(), "error={:?}", m.error);
    assert_eq!(m.ws_ok, Some(true));
    assert!(
        started.elapsed() >= Duration::from_millis(150),
        "slow mock really delayed"
    );
}

#[tokio::test]
async fn tls_hang_times_out_unverified_and_retries() {
    let started = Instant::now();
    let (m, connections) = run_fine(Behavior::TlsHang).await;
    assert!(!m.verified());
    assert_eq!(m.ws_ok, None, "WS probe only runs after HTTP passes");
    let err = m.error.clone().unwrap_or_default();
    assert!(err.contains("timeout"), "classified as timeout, got {err}");
    assert!(!m.export_primary(false));
    assert!(!m.export_primary(true));
    // Trace attempt + one retry + root fallback, each bounded by the
    // short test timeout: total stays in seconds, never 8s x 3.
    assert!(connections.load(Ordering::SeqCst) >= 2, "retry happened");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "bounded by injected timeout, took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn tls_garbage_unverified_classified() {
    let (m, _) = run_fine(Behavior::TlsGarbage).await;
    assert!(!m.verified());
    assert_eq!(m.ws_ok, None);
    let err = m.error.clone().unwrap_or_default();
    assert!(
        err.starts_with("tls:") || err.contains("reset") || err.contains("invalid"),
        "TLS-stage failure classified, got {err}"
    );
    assert!(!m.export_primary(false));
}

#[tokio::test]
async fn tcp_refused_classified() {
    // Bind then drop to get a port nothing listens on.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let m = probe_tcp(EntryCandidate {
        ip: "127.0.0.1".to_string(),
        port,
    })
    .await;
    assert!(m.tcp_median_ms.is_none());
    let err = m.error.clone().unwrap_or_default();
    assert!(err.contains("refused"), "got {err}");
    assert!(!m.verified());
    assert!(!m.export_primary(false));
}

#[test]
fn export_primary_matrix() {
    // Pure selection logic over the shapes the testbed produces.
    let mut good = candidate(443);
    good.http_ok = true;
    good.tls_ms = Some(90.0);
    good.ws_ok = Some(true);
    good.fine_done = true;

    let mut ws_broken = good.clone();
    ws_broken.ws_ok = Some(false);

    let mut ws_unknown = good.clone();
    ws_unknown.ws_ok = None;

    let mut unverified_fast = candidate(443);
    unverified_fast.fine_done = true;
    unverified_fast.error = Some("tls:reset".to_string());

    let mut tail_fail = good.clone();
    tail_fail.tcp_median_ms = Some(49.0);
    tail_fail.tcp_p95_ms = Some(1067.0);

    let mut median_fail = good.clone();
    median_fail.tcp_median_ms = Some(140.0);
    median_fail.tcp_p95_ms = Some(200.0);

    // Host proved WS-capable: only WS-proven + verified + dual-pass.
    assert!(good.export_primary(true));
    assert!(!ws_broken.export_primary(true));
    assert!(!ws_unknown.export_primary(true));
    assert!(!unverified_fast.export_primary(true));
    assert!(!tail_fail.export_primary(true), "p95 gate is hard");
    assert!(!median_fail.export_primary(true), "median gate is hard");

    // No entry proved WS (host may not be a WS endpoint): WS state
    // alone must not empty the export, but verification and both
    // latency gates still apply.
    assert!(ws_unknown.export_primary(false));
    assert!(!unverified_fast.export_primary(false));
    assert!(!tail_fail.export_primary(false));
}

#[tokio::test]
async fn alt_port_retest_rescues_reset_entry() {
    // Field shape 2026-12-26: primary port TLS dies for this SNI
    // (garbage/reset class), an alternate HTTPS port answers fine.
    // The entry must come back verified on the alternate port, WS
    // probed there too, and export-primary on that port.
    let primary = start_mock(Behavior::TlsGarbage).await;
    let alt = start_mock(Behavior::Good).await;
    // Both mocks share the hostname; connector must trust the alt
    // cert (primary never completes TLS, so its cert is unused).
    let m = probe_fine_with(
        &alt.connector,
        candidate(primary.port),
        HOST,
        SHORT,
        false,
        &[alt.port],
    )
    .await;
    assert!(m.verified(), "error={:?}", m.error);
    assert_eq!(m.port, alt.port, "working port becomes the entry port");
    assert!(m.alt_port_used);
    assert_eq!(m.colo.as_deref(), Some("SIN"));
    assert_eq!(m.ws_ok, Some(true), "WS probed on the alt port");
    assert!(m.export_primary(true));
}

#[tokio::test]
async fn alt_port_all_dead_stays_unverified() {
    let primary = start_mock(Behavior::TlsGarbage).await;
    let alt = start_mock(Behavior::TlsGarbage).await;
    let m = probe_fine_with(
        &alt.connector,
        candidate(primary.port),
        HOST,
        SHORT,
        false,
        &[alt.port],
    )
    .await;
    assert!(!m.verified());
    assert_eq!(m.port, primary.port, "port unchanged when nothing works");
    assert!(!m.alt_port_used);
    assert!(!m.export_primary(false));
}
