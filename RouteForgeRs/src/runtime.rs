//! Background worker runtime: the GUI thread only renders.
//!
//! Threading model (hard requirement, 2026-12-26):
//! - GUI main thread: rendering + UI state only, never network/disk/DB blocking.
//! - This tokio multi-thread runtime (workers = CPU cores) runs all probes.
//! - Concurrency bounded by a semaphore (default 200, settings-persisted);
//!   the fine stage caps at 32 so download tests don't skew each other.
//! - Each probe has its own timeout and error isolation via `JoinSet`;
//!   one failure never aborts the batch.
//! - Results stream back over a bounded channel (backpressure); the GUI
//!   drains in batches (~100 ms) and repaints, never per-row.
//! - Cancellation via `CancellationToken`: stop button responds instantly,
//!   tasks exit gracefully, partial results are still saved.
//! - SQLite is owned by a dedicated DB actor thread (see `store.rs`);
//!   probe/GUI threads never touch the connection. Blocking DB requests
//!   from async code go through `spawn_blocking`.
//! - No locks held across `.await`; shared state kept minimal.
//!
//! Entry scan (G1), two stages:
//! 1. Fetch Cloudflare IP ranges (cache in `sources_cache`, built-in
//!    snapshot as last resort), sample candidates across all ranges.
//! 2. TCP coarse screen (3 samples each), then TLS + trace colo +
//!    download fine measurement on the fastest `fine_count` entries.
//! 3. Rank by score, batch-insert run + results + samples into SQLite.
//!
//! Acceptance: median <= 130 ms AND p95 < 300 ms (dual gates, v0.6.3).

use crate::probe::{
    fetch_cf_ranges, parse_ranges, probe_fine, probe_tcp, sample_candidates, EntryCandidate,
    EntryMeasurement, EntryScanParams, FALLBACK_RANGES, SOURCE_CACHE_NAME,
};
use crate::probe_e2e::{probe_e2e, E2eCandidate, E2eMeasurement, E2eParams};
use crate::probe_exit::{
    fetch_source_url, parse_exit_sources, probe_exit_coarse, probe_exit_fine, ExitMeasurement,
    ExitScanParams,
};
use crate::store::{DbHandle, E2eResultRow, EntryResultRow, ExitResultRow};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// Summary handed to the GUI when a scan ends.
#[derive(Debug, Clone)]
pub struct ScanSummary {
    pub total: usize,
    pub ok: usize,
    pub failed: usize,
    pub fine_done: usize,
    pub elapsed_ms: u64,
    pub best_median_ms: Option<f64>,
    pub best_p95_ms: Option<f64>,
    pub best_ip: Option<String>,
    pub best_colo: Option<String>,
    pub source_note: String,
    pub started_at: String,
    pub cancelled: bool,
}

/// Summary handed to the GUI when an exit scan ends.
#[derive(Debug, Clone)]
pub struct ExitSummary {
    pub total: usize,
    pub ok: usize,
    pub fine_done: usize,
    pub elapsed_ms: u64,
    pub best_host: Option<String>,
    pub best_country: Option<String>,
    pub best_score: Option<f64>,
    pub source_note: String,
    pub started_at: String,
    pub cancelled: bool,
}

/// Summary of a monitor re-test of the current best entries.
#[derive(Debug, Clone)]
pub struct MonitorSummary {
    pub checked: usize,
    pub ok: usize,
    pub best_median_ms: Option<f64>,
    pub best_ip: Option<String>,
    pub elapsed_ms: u64,
    pub started_at: String,
    pub cancelled: bool,
}

/// Summary handed to the GUI when an end-to-end run ends.
#[derive(Debug, Clone)]
pub struct E2eSummary {
    pub total: usize,
    pub ok: usize,
    pub elapsed_ms: u64,
    pub best_median_ms: Option<f64>,
    pub best_label: Option<String>,
    pub started_at: String,
    pub cancelled: bool,
}

/// Events streamed from a background job to the GUI (bounded channel).
#[derive(Debug)]
pub enum JobEvent {
    /// Human-readable stage/source note for the status line.
    Note(String),
    Progress {
        done: usize,
        total: usize,
    },
    /// Phase-level progress for the global/segmented progress bars:
    /// phase index within the job, display label, done/total in phase.
    Phase {
        index: usize,
        label: String,
        done: usize,
        total: usize,
    },
    EntryMeasured(Box<EntryMeasurement>),
    ExitMeasured(Box<ExitMeasurement>),
    E2eMeasured(Box<E2eMeasurement>),
    E2eFinished(Box<E2eSummary>),
    MonitorFinished(Box<MonitorSummary>),
    Finished(Box<ScanSummary>),
    ExitFinished(Box<ExitSummary>),
    Failed(String),
}

/// Handle the GUI keeps for a running job: cancel + event stream.
pub struct JobHandle {
    pub cancel: CancellationToken,
    pub events: Receiver<JobEvent>,
}

const EVENT_CHANNEL_CAPACITY: usize = 512;
const FINE_CONCURRENCY_CAP: usize = 32;

pub struct WorkerRuntime {
    runtime: tokio::runtime::Runtime,
}

impl WorkerRuntime {
    pub fn new() -> std::io::Result<Self> {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .thread_name("routeforgers-worker")
            .enable_all()
            .build()?;
        Ok(Self { runtime })
    }

    /// Spawn a full entry scan: ranges -> sample -> coarse -> fine -> save.
    pub fn spawn_entry_scan(
        &self,
        params: EntryScanParams,
        store: DbHandle,
        network_label: String,
    ) -> JobHandle {
        let cancel = CancellationToken::new();
        let (tx, rx) = std::sync::mpsc::sync_channel(EVENT_CHANNEL_CAPACITY);
        let job_cancel = cancel.clone();
        self.runtime.spawn(async move {
            run_entry_scan(params, store, network_label, tx, job_cancel).await;
        });
        JobHandle { cancel, events: rx }
    }

    /// Spawn a full exit scan: sources -> coarse -> target matrix -> save.
    pub fn spawn_exit_scan(
        &self,
        params: ExitScanParams,
        store: DbHandle,
        network_label: String,
    ) -> JobHandle {
        let cancel = CancellationToken::new();
        let (tx, rx) = std::sync::mpsc::sync_channel(EVENT_CHANNEL_CAPACITY);
        let job_cancel = cancel.clone();
        self.runtime.spawn(async move {
            run_exit_scan(params, store, network_label, tx, job_cancel).await;
        });
        JobHandle { cancel, events: rx }
    }

    /// Spawn an end-to-end combination run: entry screening on the
    /// default exit, then top entries x ProxyIP matrix (v0.7.0).
    pub fn spawn_e2e(
        &self,
        params: E2eParams,
        entries: Vec<E2eCandidate>,
        proxyips: Vec<(String, Option<String>)>,
        store: DbHandle,
        network_label: String,
    ) -> JobHandle {
        let cancel = CancellationToken::new();
        let (tx, rx) = std::sync::mpsc::sync_channel(EVENT_CHANNEL_CAPACITY);
        let job_cancel = cancel.clone();
        self.runtime.spawn(async move {
            run_e2e(
                params,
                entries,
                proxyips,
                store,
                network_label,
                tx,
                job_cancel,
            )
            .await;
        });
        JobHandle { cancel, events: rx }
    }

    /// Spawn a monitor re-test over known entry candidates (TCP only).
    pub fn spawn_monitor_retest(&self, candidates: Vec<EntryCandidate>) -> JobHandle {
        let cancel = CancellationToken::new();
        let (tx, rx) = std::sync::mpsc::sync_channel(EVENT_CHANNEL_CAPACITY);
        let job_cancel = cancel.clone();
        self.runtime.spawn(async move {
            run_monitor_retest(candidates, tx, job_cancel).await;
        });
        JobHandle { cancel, events: rx }
    }

    /// Block until a scan finishes (headless `--scan-entry` mode / tests).
    pub fn run_entry_scan_blocking(
        &self,
        params: EntryScanParams,
        store: DbHandle,
        network_label: String,
        mut on_event: impl FnMut(&JobEvent),
    ) -> Result<ScanSummary, String> {
        let handle = self.spawn_entry_scan(params, store, network_label);
        loop {
            match handle.events.recv_timeout(Duration::from_secs(120)) {
                Ok(event) => {
                    on_event(&event);
                    match event {
                        JobEvent::Finished(summary) => return Ok(*summary),
                        JobEvent::Failed(msg) => return Err(msg),
                        _ => {}
                    }
                }
                Err(e) => return Err(format!("scan event stream ended: {e}")),
            }
        }
    }
}

/// UTC timestamp `YYYY-MM-DD HH:MM:SS UTC` without a date crate.
pub fn utc_now_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_utc(secs)
}

fn format_utc(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    // Civil-from-days algorithm (Howard Hinnant).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// Send with backpressure, but never block forever after cancellation.
async fn send_event(
    tx: &SyncSender<JobEvent>,
    cancel: &CancellationToken,
    event: JobEvent,
) -> bool {
    let tx = tx.clone();
    let send = tokio::task::spawn_blocking(move || tx.send(event).is_ok());
    tokio::select! {
        _ = cancel.cancelled() => false,
        r = send => r.unwrap_or(false),
    }
}

async fn load_ranges(store: &DbHandle) -> (Vec<crate::probe::Ipv4Range>, String) {
    match fetch_cf_ranges().await {
        Ok(text) => {
            let ranges = parse_ranges(&text);
            let store2 = store.clone();
            let fetched_at = utc_now_string();
            let _ = tokio::task::spawn_blocking(move || {
                store2.put_source_cache(SOURCE_CACHE_NAME, &fetched_at, &text)
            })
            .await;
            (
                ranges,
                "IP 段来源：Cloudflare 官方列表（已缓存）".to_string(),
            )
        }
        Err(fetch_err) => {
            let store2 = store.clone();
            let cached = tokio::task::spawn_blocking(move || {
                store2.get_source_cache(SOURCE_CACHE_NAME).ok().flatten()
            })
            .await
            .ok()
            .flatten();
            match cached {
                Some((fetched_at, text)) => {
                    let ranges = parse_ranges(&text);
                    if !ranges.is_empty() {
                        return (
                            ranges,
                            format!(
                                "IP 段来源：本地缓存（{fetched_at}，在线拉取失败：{fetch_err}）"
                            ),
                        );
                    }
                    (
                        parse_ranges(FALLBACK_RANGES),
                        format!("IP 段来源：内置快照（在线拉取失败：{fetch_err}）"),
                    )
                }
                None => (
                    parse_ranges(FALLBACK_RANGES),
                    format!("IP 段来源：内置快照（在线拉取失败：{fetch_err}）"),
                ),
            }
        }
    }
}

async fn run_entry_scan(
    params: EntryScanParams,
    store: DbHandle,
    network_label: String,
    tx: SyncSender<JobEvent>,
    cancel: CancellationToken,
) {
    let started = Instant::now();
    let started_at = utc_now_string();
    let (ranges, source_note) = load_ranges(&store).await;
    if ranges.is_empty() {
        let _ = send_event(
            &tx,
            &cancel,
            JobEvent::Failed("没有可用的 IP 段".to_string()),
        )
        .await;
        return;
    }
    let _ = send_event(&tx, &cancel, JobEvent::Note(source_note.clone())).await;

    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9);
    let candidates = sample_candidates(&ranges, params.candidate_count, params.port, seed);
    let total = candidates.len();
    let _ = send_event(
        &tx,
        &cancel,
        JobEvent::Note(format!(
            "粗筛 {total} 个候选（{} 个 IP 段，并发 {}）…",
            ranges.len(),
            params.concurrency
        )),
    )
    .await;

    // ---- stage 1: TCP coarse screen ----
    let mut results: Vec<EntryMeasurement> = Vec::with_capacity(total);
    let mut cancelled = false;
    {
        let semaphore = Arc::new(Semaphore::new(params.concurrency.max(1)));
        let mut set: JoinSet<EntryMeasurement> = JoinSet::new();
        for candidate in candidates {
            let sem = semaphore.clone();
            let token = cancel.clone();
            set.spawn(async move {
                let _permit = tokio::select! {
                    _ = token.cancelled() => {
                        return EntryMeasurement {
                            ip: candidate.ip.clone(), port: candidate.port,
                            tcp_samples_ms: vec![], sample_errors: vec![],
                            tcp_median_ms: None, tcp_p95_ms: None, jitter_ms: None,
                            tls_ms: None, http_ok: false, ws_ok: None, ws_error: None, download_mbps: None, colo: None,
                            score: None, fine_done: false, alt_port_used: false,
                            error: Some("cancelled".to_string()),
                        };
                    }
                    p = sem.acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => return probe_tcp(candidate).await,
                    },
                };
                probe_tcp(candidate).await
            });
        }
        let mut done = 0usize;
        let mut last_progress = Instant::now();
        while let Some(joined) = set.join_next().await {
            if cancel.is_cancelled() {
                cancelled = true;
                set.abort_all();
                break;
            }
            done += 1;
            if let Ok(m) = joined {
                if m.tcp_median_ms.is_some() {
                    let _ = send_event(&tx, &cancel, JobEvent::EntryMeasured(Box::new(m.clone())))
                        .await;
                }
                results.push(m);
            }
            if last_progress.elapsed() >= Duration::from_millis(100) || done == total {
                last_progress = Instant::now();
                // Coarse stage is 70% of the bar.
                let scaled = (done as f64 * 0.7) as usize;
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Progress {
                        done: scaled,
                        total,
                    },
                )
                .await;
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Phase {
                        index: 0,
                        label: "入口粗筛".to_string(),
                        done,
                        total,
                    },
                )
                .await;
            }
        }
    }

    // ---- stage 2: fine measurement on the fastest ----
    let mut fine_done = 0usize;
    if !cancelled {
        results.sort_by(|a, b| {
            a.tcp_median_ms
                .unwrap_or(f64::MAX)
                .partial_cmp(&b.tcp_median_ms.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let fine_targets: Vec<EntryMeasurement> = results
            .iter()
            .filter(|m| m.tcp_median_ms.is_some())
            .take(params.fine_count)
            .cloned()
            .collect();
        let fine_total = fine_targets.len();
        let _ = send_event(
            &tx,
            &cancel,
            JobEvent::Note(format!("精测前 {fine_total} 个入口（TLS + 落地 + 下载）…")),
        )
        .await;
        let semaphore = Arc::new(Semaphore::new(
            params.concurrency.clamp(1, FINE_CONCURRENCY_CAP),
        ));
        let mut set: JoinSet<EntryMeasurement> = JoinSet::new();
        for m in fine_targets {
            let sem = semaphore.clone();
            let token = cancel.clone();
            let host = params.test_host.clone();
            set.spawn(async move {
                let _permit = tokio::select! {
                    _ = token.cancelled() => return m,
                    p = sem.acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => return m,
                    },
                };
                probe_fine(m, &host).await
            });
        }
        let mut last_progress = Instant::now();
        while let Some(joined) = set.join_next().await {
            if cancel.is_cancelled() {
                cancelled = true;
                set.abort_all();
                break;
            }
            if let Ok(m) = joined {
                fine_done += 1;
                if let Some(slot) = results
                    .iter_mut()
                    .find(|r| r.ip == m.ip && r.port == m.port)
                {
                    *slot = m.clone();
                }
                let _ = send_event(&tx, &cancel, JobEvent::EntryMeasured(Box::new(m))).await;
            }
            if last_progress.elapsed() >= Duration::from_millis(100) || fine_done == fine_total {
                last_progress = Instant::now();
                let scaled = if fine_total > 0 {
                    (total as f64 * (0.7 + 0.3 * fine_done as f64 / fine_total as f64)) as usize
                } else {
                    total
                };
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Progress {
                        done: scaled.min(total),
                        total,
                    },
                )
                .await;
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Phase {
                        index: 1,
                        label: "入口精测".to_string(),
                        done: fine_done,
                        total: fine_total,
                    },
                )
                .await;
            }
        }
    }

    // ---- rank, save, summarize ----
    results.retain(|m| m.error.as_deref() != Some("cancelled"));
    results.sort_by(|a, b| {
        b.score
            .unwrap_or(f64::MIN)
            .partial_cmp(&a.score.unwrap_or(f64::MIN))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let ok = results.iter().filter(|m| m.tcp_median_ms.is_some()).count();
    let failed = results.len() - ok;
    let best = results
        .iter()
        .filter(|m| m.tcp_median_ms.is_some())
        .min_by(|a, b| {
            a.tcp_median_ms
                .unwrap_or(f64::MAX)
                .partial_cmp(&b.tcp_median_ms.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    let summary = ScanSummary {
        total,
        ok,
        failed,
        fine_done,
        elapsed_ms: started.elapsed().as_millis() as u64,
        best_median_ms: best.and_then(|m| m.tcp_median_ms),
        best_p95_ms: best.and_then(|m| m.tcp_p95_ms),
        best_ip: best.map(|m| m.ip.clone()),
        best_colo: best.and_then(|m| m.colo.clone()),
        source_note,
        started_at: started_at.clone(),
        cancelled,
    };

    let rows: Vec<EntryResultRow> = results
        .iter()
        .enumerate()
        .map(|(i, m)| {
            // Rebuild per-sample rows: successes in order, errors aligned.
            let mut samples = Vec::new();
            let mut ok_iter = m.tcp_samples_ms.iter();
            for err in &m.sample_errors {
                match err {
                    None => samples.push((ok_iter.next().copied(), true, None)),
                    Some(e) => samples.push((None, false, Some(e.clone()))),
                }
            }
            EntryResultRow {
                ip: m.ip.clone(),
                port: m.port,
                tcp_median_ms: m.tcp_median_ms,
                tcp_p95_ms: m.tcp_p95_ms,
                tls_ms: m.tls_ms,
                download_mbps: m.download_mbps,
                colo: m.colo.clone(),
                score: m.score,
                rank: Some(i as i64 + 1),
                error: m.error.clone(),
                http_ok: m.http_ok,
                ws_ok: m.ws_ok,
                ws_error: m.ws_error.clone(),
                samples,
            }
        })
        .collect();
    let status = if cancelled { "cancelled" } else { "done" }.to_string();
    let params_json = params.to_json();
    let finished_at = utc_now_string();
    let store2 = store.clone();
    let save = tokio::task::spawn_blocking(move || {
        store2.insert_entry_run(
            started_at,
            finished_at,
            network_label,
            params_json,
            status,
            rows,
        )
    })
    .await;
    if let Ok(Err(e)) = save {
        let _ = send_event(
            &tx,
            &CancellationToken::new(),
            JobEvent::Note(format!("结果写入 SQLite 失败：{e}")),
        )
        .await;
    }
    let _ = send_event(
        &tx,
        &CancellationToken::new(),
        JobEvent::Progress { done: total, total },
    )
    .await;
    let _ = send_event(
        &tx,
        &CancellationToken::new(),
        JobEvent::Finished(Box::new(summary)),
    )
    .await;
}

async fn run_exit_scan(
    params: ExitScanParams,
    store: DbHandle,
    network_label: String,
    tx: SyncSender<JobEvent>,
    cancel: CancellationToken,
) {
    let started = Instant::now();
    let started_at = utc_now_string();
    // Gather candidates: editable source text + optional remote URLs
    // (cached in sources_cache, cache used when a fetch fails).
    let mut candidates = parse_exit_sources(&params.sources_text);
    let mut source_notes: Vec<String> = vec![format!("本地源 {} 个候选", candidates.len())];
    for url in params
        .source_urls
        .split(['\n', ',', ';'])
        .map(|u| u.trim())
        .filter(|u| !u.is_empty())
    {
        let cache_name = format!("exit-source:{url}");
        match fetch_source_url(url).await {
            Ok(text) => {
                let store2 = store.clone();
                let fetched_at = utc_now_string();
                let (name2, text2) = (cache_name.clone(), text.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    store2.put_source_cache(&name2, &fetched_at, &text2)
                })
                .await;
                let extra = parse_exit_sources(&text);
                source_notes.push(format!("远程源 {url} +{} 个（已缓存）", extra.len()));
                candidates.extend(extra);
            }
            Err(e) => {
                let store2 = store.clone();
                let name2 = cache_name.clone();
                let cached = tokio::task::spawn_blocking(move || {
                    store2.get_source_cache(&name2).ok().flatten()
                })
                .await
                .ok()
                .flatten();
                match cached {
                    Some((fetched_at, text)) => {
                        let extra = parse_exit_sources(&text);
                        source_notes.push(format!(
                            "远程源 {url} 拉取失败（{e}），用缓存 {fetched_at} +{} 个",
                            extra.len()
                        ));
                        candidates.extend(extra);
                    }
                    None => source_notes.push(format!("远程源 {url} 拉取失败（{e}），无缓存")),
                }
            }
        }
    }
    // Dedupe across sources.
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|c| seen.insert((c.host.clone(), c.port)));
    let total = candidates.len();
    let source_note = source_notes.join("；");
    if total == 0 {
        let _ = send_event(
            &tx,
            &cancel,
            JobEvent::Failed("没有出口候选：请在出口页填写 ProxyIP 源".to_string()),
        )
        .await;
        return;
    }
    let _ = send_event(&tx, &cancel, JobEvent::Note(source_note.clone())).await;

    // ---- stage 1: TCP coarse ----
    let mut results: Vec<ExitMeasurement> = Vec::with_capacity(total);
    let mut cancelled = false;
    {
        let semaphore = Arc::new(Semaphore::new(params.concurrency.max(1)));
        let mut set: JoinSet<ExitMeasurement> = JoinSet::new();
        for candidate in candidates {
            let sem = semaphore.clone();
            let token = cancel.clone();
            set.spawn(async move {
                let _permit = tokio::select! {
                    _ = token.cancelled() => {
                        let mut m = probe_exit_coarse(candidate.clone()).await;
                        m.error = Some("cancelled".to_string());
                        return m;
                    }
                    p = sem.acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => return probe_exit_coarse(candidate).await,
                    },
                };
                probe_exit_coarse(candidate).await
            });
        }
        let mut done = 0usize;
        let mut last_progress = Instant::now();
        while let Some(joined) = set.join_next().await {
            if cancel.is_cancelled() {
                cancelled = true;
                set.abort_all();
                break;
            }
            done += 1;
            if let Ok(m) = joined {
                if m.tcp_median_ms.is_some() {
                    let _ =
                        send_event(&tx, &cancel, JobEvent::ExitMeasured(Box::new(m.clone()))).await;
                }
                results.push(m);
            }
            if last_progress.elapsed() >= Duration::from_millis(100) || done == total {
                last_progress = Instant::now();
                let scaled = (done as f64 * 0.4) as usize;
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Progress {
                        done: scaled,
                        total,
                    },
                )
                .await;
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Phase {
                        index: 0,
                        label: "出口粗筛".to_string(),
                        done,
                        total,
                    },
                )
                .await;
            }
        }
    }

    // ---- stage 2: target matrix on the fastest ----
    let mut fine_done = 0usize;
    if !cancelled {
        results.sort_by(|a, b| {
            a.tcp_median_ms
                .unwrap_or(f64::MAX)
                .partial_cmp(&b.tcp_median_ms.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let fine_targets: Vec<ExitMeasurement> = results
            .iter()
            .filter(|m| m.tcp_median_ms.is_some())
            .take(params.fine_count)
            .cloned()
            .collect();
        let fine_total = fine_targets.len();
        let _ = send_event(
            &tx,
            &cancel,
            JobEvent::Note(format!(
                "目标矩阵精测前 {fine_total} 个出口（{} 个目标站）…",
                params.targets.len()
            )),
        )
        .await;
        let semaphore = Arc::new(Semaphore::new(params.concurrency.clamp(1, 16)));
        let mut set: JoinSet<ExitMeasurement> = JoinSet::new();
        for m in fine_targets {
            let sem = semaphore.clone();
            let token = cancel.clone();
            let targets = params.targets.clone();
            set.spawn(async move {
                let _permit = tokio::select! {
                    _ = token.cancelled() => return m,
                    p = sem.acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => return m,
                    },
                };
                probe_exit_fine(m, &targets).await
            });
        }
        let mut last_progress = Instant::now();
        while let Some(joined) = set.join_next().await {
            if cancel.is_cancelled() {
                cancelled = true;
                set.abort_all();
                break;
            }
            if let Ok(m) = joined {
                fine_done += 1;
                if let Some(slot) = results
                    .iter_mut()
                    .find(|r| r.host == m.host && r.port == m.port)
                {
                    *slot = m.clone();
                }
                let _ = send_event(&tx, &cancel, JobEvent::ExitMeasured(Box::new(m))).await;
            }
            if last_progress.elapsed() >= Duration::from_millis(100) || fine_done == fine_total {
                last_progress = Instant::now();
                let scaled = if fine_total > 0 {
                    (total as f64 * (0.4 + 0.6 * fine_done as f64 / fine_total as f64)) as usize
                } else {
                    total
                };
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Progress {
                        done: scaled.min(total),
                        total,
                    },
                )
                .await;
                let _ = send_event(
                    &tx,
                    &cancel,
                    JobEvent::Phase {
                        index: 1,
                        label: "出口精测".to_string(),
                        done: fine_done,
                        total: fine_total,
                    },
                )
                .await;
            }
        }
    }

    results.retain(|m| m.error.as_deref() != Some("cancelled"));
    results.sort_by(|a, b| {
        b.score
            .unwrap_or(f64::MIN)
            .partial_cmp(&a.score.unwrap_or(f64::MIN))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let ok = results.iter().filter(|m| m.tcp_median_ms.is_some()).count();
    let best = results.iter().find(|m| m.tcp_median_ms.is_some());
    let summary = ExitSummary {
        total,
        ok,
        fine_done,
        elapsed_ms: started.elapsed().as_millis() as u64,
        best_host: best.map(|m| m.host.clone()),
        best_country: best.and_then(|m| m.country().map(|c| c.to_string())),
        best_score: best.and_then(|m| m.score),
        source_note,
        started_at: started_at.clone(),
        cancelled,
    };
    let rows: Vec<ExitResultRow> = results
        .iter()
        .enumerate()
        .map(|(i, m)| ExitResultRow {
            host: m.host.clone(),
            port: m.port,
            label: m.label.clone(),
            country: m.country().map(|c| c.to_string()),
            exit_ip: m.exit_ip.clone(),
            colo: m.colo.clone(),
            tcp_median_ms: m.tcp_median_ms,
            tcp_p95_ms: m.tcp_p95_ms,
            score: m.score,
            rank: Some(i as i64 + 1),
            error: m.error.clone(),
            targets: m
                .targets
                .iter()
                .map(|t| {
                    (
                        t.host.clone(),
                        t.median_ms,
                        t.p95_ms,
                        t.ok_count as i64,
                        t.attempts as i64,
                        t.error.clone(),
                    )
                })
                .collect(),
        })
        .collect();
    let status = if cancelled { "cancelled" } else { "done" }.to_string();
    let params_json = params.to_json();
    let finished_at = utc_now_string();
    let store2 = store.clone();
    let save = tokio::task::spawn_blocking(move || {
        store2.insert_exit_run(
            started_at,
            finished_at,
            network_label,
            params_json,
            status,
            rows,
        )
    })
    .await;
    if let Ok(Err(e)) = save {
        let _ = send_event(
            &tx,
            &CancellationToken::new(),
            JobEvent::Note(format!("出口结果写入 SQLite 失败：{e}")),
        )
        .await;
    }
    let _ = send_event(
        &tx,
        &CancellationToken::new(),
        JobEvent::Progress { done: total, total },
    )
    .await;
    let _ = send_event(
        &tx,
        &CancellationToken::new(),
        JobEvent::ExitFinished(Box::new(summary)),
    )
    .await;
}

async fn run_monitor_retest(
    candidates: Vec<EntryCandidate>,
    tx: SyncSender<JobEvent>,
    cancel: CancellationToken,
) {
    let started = Instant::now();
    let started_at = utc_now_string();
    let total = candidates.len();
    let semaphore = Arc::new(Semaphore::new(50));
    let mut set: JoinSet<EntryMeasurement> = JoinSet::new();
    for candidate in candidates {
        let sem = semaphore.clone();
        let token = cancel.clone();
        set.spawn(async move {
            let _permit = tokio::select! {
                _ = token.cancelled() => {
                    let mut m = probe_tcp(candidate.clone()).await;
                    m.error = Some("cancelled".to_string());
                    return m;
                }
                p = sem.acquire_owned() => match p {
                    Ok(p) => p,
                    Err(_) => return probe_tcp(candidate).await,
                },
            };
            probe_tcp(candidate).await
        });
    }
    let mut results = Vec::new();
    let mut cancelled = false;
    let mut done = 0usize;
    while let Some(joined) = set.join_next().await {
        if cancel.is_cancelled() {
            cancelled = true;
            set.abort_all();
            break;
        }
        done += 1;
        if let Ok(m) = joined {
            results.push(m);
        }
        let _ = send_event(&tx, &cancel, JobEvent::Progress { done, total }).await;
        let _ = send_event(
            &tx,
            &cancel,
            JobEvent::Phase {
                index: 0,
                label: "入口复测".to_string(),
                done,
                total,
            },
        )
        .await;
    }
    results.retain(|m| m.error.as_deref() != Some("cancelled"));
    let best = results
        .iter()
        .filter(|m| m.tcp_median_ms.is_some())
        .min_by(|a, b| {
            a.tcp_median_ms
                .unwrap_or(f64::MAX)
                .partial_cmp(&b.tcp_median_ms.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    let summary = MonitorSummary {
        checked: total,
        ok: results.iter().filter(|m| m.tcp_median_ms.is_some()).count(),
        best_median_ms: best.and_then(|m| m.tcp_median_ms),
        best_ip: best.map(|m| m.ip.clone()),
        elapsed_ms: started.elapsed().as_millis() as u64,
        started_at,
        cancelled,
    };
    let _ = send_event(
        &tx,
        &CancellationToken::new(),
        JobEvent::MonitorFinished(Box::new(summary)),
    )
    .await;
}

/// End-to-end combination run (v0.7.0), staged elimination:
/// phase 0 measures each candidate entry against the baseline exit
/// (no ProxyIP specified, path `/`); the best entries (by measured
/// TTFB median) advance to phase 1, the entry x exit matrix where
/// the baseline (Worker direct / backend-configured exit) is ranked
/// in the same table, same metric, as every pinned ProxyIP. Concurrency is semaphore-bounded; results stream to
/// the GUI and land in `e2e_results` in one transaction.
async fn run_e2e(
    params: E2eParams,
    entries: Vec<E2eCandidate>,
    proxyips: Vec<(String, Option<String>)>,
    store: DbHandle,
    network_label: String,
    tx: SyncSender<JobEvent>,
    cancel: CancellationToken,
) {
    let started = Instant::now();
    let started_at = utc_now_string();
    let concurrency = params.concurrency.clamp(1, 16);
    // v0.7.2: screening and matrix limited separately; the matrix
    // (same entries x many exits against one Worker) runs at half
    // the screening concurrency. Field data at 16-way full-chain
    // concurrency showed mass inner-tls/ws timeouts.
    let screen_concurrency = concurrency.min(4);
    let matrix_concurrency = (concurrency / 2).clamp(1, 4);

    async fn measure_batch(
        candidates: Vec<E2eCandidate>,
        params: &E2eParams,
        concurrency: usize,
        phase_index: usize,
        phase_label: &str,
        tx: &SyncSender<JobEvent>,
        cancel: &CancellationToken,
    ) -> (Vec<E2eMeasurement>, bool) {
        let total = candidates.len();
        let semaphore = Arc::new(Semaphore::new(concurrency));
        let mut set: JoinSet<E2eMeasurement> = JoinSet::new();
        for cand in candidates {
            let sem = semaphore.clone();
            let token = cancel.clone();
            let params = params.clone();
            set.spawn(async move {
                let _permit = tokio::select! {
                    _ = token.cancelled() => {
                        return E2eMeasurement {
                            entry_ip: cand.entry_ip.clone(),
                            entry_port: cand.entry_port,
                            colo: cand.colo.clone(),
                            proxyip: cand.proxyip.clone(),
                            proxy_country: cand.proxy_country.clone(),
                            phase: cand.phase,
                            target_host: params.target_host.clone(),
                            samples_ms: Vec::new(),
                            median_ms: None,
                            p95_ms: None,
                            steady_samples_ms: Vec::new(),
                            steady_median_ms: None,
                            steady_p95_ms: None,
                            priority_tier: cand.priority_tier,
                            ok_count: 0,
                            attempts: 0,
                            tcp_ms: None,
                            tls_ms: None,
                            ws_ms: None,
                            inner_ms: None,
                            http_status: None,
                            error: Some("cancelled".to_string()),
                        };
                    }
                    p = sem.acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => return probe_e2e(cand, params).await,
                    },
                };
                probe_e2e(cand, params).await
            });
        }
        let mut out = Vec::with_capacity(total);
        let mut done = 0usize;
        let mut cancelled = false;
        while let Some(joined) = set.join_next().await {
            if cancel.is_cancelled() {
                cancelled = true;
                set.abort_all();
                break;
            }
            done += 1;
            if let Ok(m) = joined {
                let _ = send_event(tx, cancel, JobEvent::E2eMeasured(Box::new(m.clone()))).await;
                out.push(m);
            }
            let _ = send_event(
                tx,
                cancel,
                JobEvent::Phase {
                    index: phase_index,
                    label: phase_label.to_string(),
                    done,
                    total,
                },
            )
            .await;
            let _ = send_event(tx, cancel, JobEvent::Progress { done, total }).await;
        }
        (out, cancelled)
    }

    fn rank_key(m: &E2eMeasurement) -> (bool, f64) {
        // Successful first, then fastest success-rate-adjusted
        // steady-state median (v0.7.2: 1/3-connected rows are
        // penalized, timeouts never enter the median itself).
        (
            m.adjusted_rank_ms().is_none(),
            m.adjusted_rank_ms().unwrap_or(f64::MAX),
        )
    }

    // Phase 0: entry screening on the default exit (2 samples).
    let mut screen_params = params.clone();
    screen_params.samples = params.samples.clamp(1, 2);
    let screen_candidates: Vec<E2eCandidate> = entries
        .iter()
        .map(|e| E2eCandidate {
            proxyip: None,
            proxy_country: None,
            phase: 0,
            ..e.clone()
        })
        .collect();
    let _ = send_event(
        &tx,
        &cancel,
        JobEvent::Note(format!(
            "端到端筛选：{} 个入口 × Worker直连基线（不指定ProxyIP，目标 {}，并发 {}）…",
            screen_candidates.len(),
            params.target_host,
            screen_concurrency
        )),
    )
    .await;
    let (mut screen, mut cancelled) = measure_batch(
        screen_candidates,
        &screen_params,
        screen_concurrency,
        0,
        "入口端到端筛选",
        &tx,
        &cancel,
    )
    .await;
    screen.sort_by(|a, b| {
        rank_key(a)
            .partial_cmp(&rank_key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Phase 1: top entries x (baseline no-ProxyIP + each ProxyIP).
    // The baseline is a first-class combination in the same ranking,
    // so "is direct faster?" is answered by measurement.
    let mut matrix: Vec<E2eMeasurement> = Vec::new();
    if !cancelled {
        // Matrix slots: connected primary entries (verified+dual+WS,
        // tier 0) are guaranteed in first — screening noise must not
        // eliminate a 49ms HKG dual-pass entry for a 190ms LAX one —
        // remaining slots fill by steady-state median.
        let mut top: Vec<&E2eMeasurement> = Vec::new();
        for m in screen
            .iter()
            .filter(|m| m.rank_ms().is_some() && m.priority_tier == 0)
        {
            if top.len() < 5 {
                top.push(m);
            }
        }
        for m in screen.iter().filter(|m| m.rank_ms().is_some()) {
            if top.len() >= 5 {
                break;
            }
            if !top
                .iter()
                .any(|t| t.entry_ip == m.entry_ip && t.entry_port == m.entry_port)
            {
                top.push(m);
            }
        }
        let mut candidates: Vec<E2eCandidate> = Vec::new();
        for m in &top {
            let orig = entries
                .iter()
                .find(|e| e.entry_ip == m.entry_ip && e.entry_port == m.entry_port);
            candidates.push(E2eCandidate {
                entry_ip: m.entry_ip.clone(),
                entry_port: m.entry_port,
                colo: m.colo.clone(),
                proxyip: None,
                proxy_country: None,
                phase: 1,
                entry_median_ms: orig.and_then(|e| e.entry_median_ms),
                entry_p95_ms: orig.and_then(|e| e.entry_p95_ms),
                priority_tier: m.priority_tier,
            });
            for (host_port, country) in &proxyips {
                candidates.push(E2eCandidate {
                    entry_ip: m.entry_ip.clone(),
                    entry_port: m.entry_port,
                    colo: m.colo.clone(),
                    proxyip: Some(host_port.clone()),
                    proxy_country: country.clone(),
                    phase: 1,
                    entry_median_ms: orig.and_then(|e| e.entry_median_ms),
                    entry_p95_ms: orig.and_then(|e| e.entry_p95_ms),
                    priority_tier: m.priority_tier,
                });
            }
        }
        let _ = send_event(
            &tx,
            &cancel,
            JobEvent::Note(format!(
                "端到端组合：Top {} 入口 × {} 个出口（含 Worker直连基线）= {} 组合，每组合 {} 次冷启动采样+稳态往返，稳态中位数排名…",
                top.len(),
                proxyips.len() + 1,
                candidates.len(),
                params.samples
            )),
        )
        .await;
        let (rows, c) = measure_batch(
            candidates,
            &params,
            matrix_concurrency,
            1,
            "入口×ProxyIP 组合",
            &tx,
            &cancel,
        )
        .await;
        matrix = rows;
        cancelled = c;
    }

    let mut all: Vec<E2eMeasurement> = screen;
    all.extend(matrix);
    // Rank: phase-1 matrix first (the real combinations), then screen.
    all.sort_by(|a, b| {
        b.phase.cmp(&a.phase).then_with(|| {
            rank_key(a)
                .partial_cmp(&rank_key(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    let ok = all.iter().filter(|m| m.rank_ms().is_some()).count();
    let best = all.iter().find(|m| m.phase == 1 && m.rank_ms().is_some());
    let summary = E2eSummary {
        total: all.len(),
        ok,
        elapsed_ms: started.elapsed().as_millis() as u64,
        best_median_ms: best.and_then(|m| m.rank_ms()),
        best_label: best.map(|m| {
            format!(
                "{}:{}（{}）→ {}",
                m.entry_ip,
                m.entry_port,
                m.colo.as_deref().unwrap_or("UNK"),
                m.exit_label()
            )
        }),
        started_at: started_at.clone(),
        cancelled,
    };
    // Persist (params_json deliberately excludes the UUID).
    let rows: Vec<E2eResultRow> = all
        .iter()
        .enumerate()
        .map(|(i, m)| E2eResultRow {
            entry_ip: m.entry_ip.clone(),
            entry_port: m.entry_port,
            colo: m.colo.clone(),
            proxyip: m.proxyip.clone(),
            proxy_country: m.proxy_country.clone(),
            phase: i64::from(m.phase),
            target_host: m.target_host.clone(),
            median_ms: m.median_ms,
            p95_ms: m.p95_ms,
            steady_median_ms: m.steady_median_ms,
            steady_p95_ms: m.steady_p95_ms,
            ok_count: m.ok_count as i64,
            attempts: m.attempts as i64,
            tcp_ms: m.tcp_ms,
            tls_ms: m.tls_ms,
            ws_ms: m.ws_ms,
            inner_ms: m.inner_ms,
            http_status: m.http_status.map(i64::from),
            error: m.error.clone(),
            rank: i as i64 + 1,
        })
        .collect();
    let params_json = format!(
        "{{\"domain\":\"{}\",\"target\":\"{}\",\"samples\":{},\"concurrency\":{}}}",
        params.domain, params.target_host, params.samples, concurrency
    );
    let finished_at = utc_now_string();
    let status = if cancelled { "cancelled" } else { "done" }.to_string();
    let _ = tokio::task::spawn_blocking(move || {
        store.insert_e2e_run(
            started_at,
            finished_at,
            network_label,
            params_json,
            status,
            rows,
        )
    })
    .await;
    let _ = send_event(&tx, &cancel, JobEvent::E2eFinished(Box::new(summary))).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_format_known_epochs() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00 UTC");
        // 2026-12-26 05:00:00 UTC
        assert_eq!(format_utc(1798261200), "2026-12-26 05:00:00 UTC");
    }

    #[test]
    fn headless_scan_pipeline_against_fallback_ranges() {
        // Small real scan: proves ranges->sample->coarse->fine->save wiring.
        // Network may be restricted in some sandboxes; then ok may be 0 but
        // the pipeline must still finish and persist a run.
        let store = DbHandle::open_in_memory().unwrap();
        let rt = WorkerRuntime::new().unwrap();
        let params = EntryScanParams {
            candidate_count: 60,
            concurrency: 30,
            fine_count: 5,
            ..Default::default()
        };
        let summary = rt
            .run_entry_scan_blocking(params, store.clone(), "test".to_string(), |_| {})
            .unwrap();
        assert_eq!(summary.total, 60);
        assert_eq!(summary.ok + summary.failed, 60);
        assert_eq!(store.count_runs().unwrap(), 1);
        assert!(store.latest_run().unwrap().is_some());
    }
}
