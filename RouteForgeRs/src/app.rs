//! egui GUI: five pages, commercial-grade dark theme, SQLite settings.
//!
//! Design system (G0.1): every page is built only from the tokens below —
//! spacing scale, five-tier type scale, radii, and color tokens — so
//! alignment and rhythm stay identical across pages and window sizes.
//! Sample data is always labelled; feature stages wire in real data.

use crate::engine::{combine, decimate, Combination, EntryCand, ExitCand};
use crate::export::{generate, ExportEntry, ExportFormat, ExportParams};
use crate::fonts::heading_font;
use crate::probe::{EntryCandidate, EntryMeasurement, EntryScanParams};
use crate::probe_e2e::{proxyip_path, E2eCandidate, E2eMeasurement, E2eParams, DEFAULT_E2E_TARGET};
use crate::probe_exit::{
    parse_targets, ExitMeasurement, ExitScanParams, DEFAULT_EXIT_SOURCES, DEFAULT_TARGETS,
};
use crate::runtime::{E2eSummary, ExitSummary, JobEvent, JobHandle, ScanSummary, WorkerRuntime};
use crate::store::{CombinationRow, DbHandle, LatestRun};
use egui::{Align, Color32, Layout, RichText};
use std::time::Instant;

// ---------- design tokens ----------
mod token {
    use egui::Color32;
    // Spacing scale
    pub const SP1: f32 = 4.0;
    pub const SP2: f32 = 8.0;
    pub const SP3: f32 = 12.0;
    pub const SP4: f32 = 16.0;
    pub const PAGE_PAD_X: f32 = 24.0;
    pub const PAGE_PAD_Y: f32 = 14.0;
    pub const PANEL_PAD: i8 = 12;
    // Type scale (five tiers)
    pub const FONT_PAGE: f32 = 27.0;
    pub const FONT_SECTION: f32 = 18.0;
    pub const FONT_BIG: f32 = 30.0;
    pub const FONT_BODY: f32 = 15.5;
    pub const FONT_SMALL: f32 = 12.5;
    pub const FONT_TABLE: f32 = 14.5;
    // Radii / control sizes
    pub const RADIUS_CARD: u8 = 14;
    pub const RADIUS_CTRL: u8 = 9;
    pub const CTRL_H: f32 = 32.0;
    pub const NAV_ITEM_H: f32 = 58.0;
    pub const ROW_H: f32 = 28.0;
    // One progress-bar geometry everywhere (top bar, segmented bars,
    // dashboard task card): same height/radius/track/fill (v0.6.5).
    pub const PROGRESS_H: f32 = 8.0;
    pub const PROGRESS_RADIUS: f32 = 4.0;
    pub const PROGRESS_TRACK: Color32 = Color32::from_rgb(0x23, 0x2C, 0x58);
    // Colors: layered blue-violet backgrounds, cyan/violet neon accents
    pub const BG_APP: Color32 = Color32::from_rgb(0x0E, 0x12, 0x2C);
    pub const BG_PANEL: Color32 = Color32::from_rgb(0x13, 0x18, 0x38);
    pub const BG_CARD: Color32 = Color32::from_rgb(0x1C, 0x23, 0x4E);
    pub const BG_INPUT: Color32 = Color32::from_rgb(0x0B, 0x0F, 0x27);
    pub const BG_HOVER: Color32 = Color32::from_rgb(0x2B, 0x34, 0x6E);
    pub const BG_SELECTED: Color32 = Color32::from_rgb(0x3A, 0x31, 0x8C);
    pub const ROW_ALT: Color32 = Color32::from_rgb(0x16, 0x1C, 0x42);
    pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x34, 0x68);
    // Separator/border lines: only slightly lighter than the panel
    // background, low contrast (v0.6.2 user feedback: lines too bright).
    pub const BORDER_SOFT: Color32 = Color32::from_rgb(0x1D, 0x24, 0x4A);
    pub const TEXT: Color32 = Color32::from_rgb(0xED, 0xF0, 0xFF);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9D, 0xA7, 0xCC);
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x6E, 0x78, 0xA3);
    pub const ACCENT: Color32 = Color32::from_rgb(0x38, 0xE1, 0xFF);
    pub const ACCENT2: Color32 = Color32::from_rgb(0x9D, 0x7B, 0xFF);
    pub const PRIMARY_FILL: Color32 = Color32::from_rgb(0x5B, 0x4B, 0xD6);
    pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xBE, 0x5C);
    pub const WARN_BG: Color32 = Color32::from_rgb(0x33, 0x27, 0x12);
    pub const WARN_BORDER: Color32 = Color32::from_rgb(0x6E, 0x52, 0x1C);
    pub const SECONDARY_FILL: Color32 = Color32::from_rgb(0x1E, 0x2A, 0x5E);
    pub const SECONDARY_FG: Color32 = Color32::from_rgb(0xDC, 0xE6, 0xFF);
    pub const SECONDARY_FILL_DISABLED: Color32 = Color32::from_rgb(0x1A, 0x21, 0x47);
    pub const ROW_SELECTED: Color32 = Color32::from_rgb(0x33, 0x2B, 0x7A);
}
use token::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    EntryScan,
    ExitTest,
    Combine,
    ConfigMonitor,
}

impl Page {
    pub fn from_key(key: &str) -> Self {
        match key {
            "entry" => Page::EntryScan,
            "exit" => Page::ExitTest,
            "combine" => Page::Combine,
            "config" => Page::ConfigMonitor,
            _ => Page::Dashboard,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Page::Dashboard => "仪表盘",
            Page::EntryScan => "入口扫描",
            Page::ExitTest => "出口测评",
            Page::Combine => "组合推荐",
            Page::ConfigMonitor => "配置与监控",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Page::Dashboard => "当前最优组合与线路趋势一览",
            Page::EntryScan => "扫描 Cloudflare 入口，找出最快的落地线路",
            Page::ExitTest => "测评各国出口到目标站点的真实延迟",
            Page::Combine => "入口 × 出口组合评分，给出最优搭配",
            Page::ConfigMonitor => "生成配置文本，持续监控线路质量",
        }
    }

    fn stage_hint(self) -> &'static str {
        match self {
            Page::Dashboard => "任务状态与最优组合",
            Page::EntryScan => "真实扫描已接通",
            Page::ExitTest => "真实测评已接通",
            Page::Combine => "组合引擎已接通",
            Page::ConfigMonitor => "导出与监控已接通",
        }
    }
}

/// User settings, persisted in the SQLite `settings` table.
pub struct Settings {
    pub network_label: String,
    pub candidate_count: usize,
    pub concurrency: usize,
    pub port: u16,
    pub top_n: usize,
    pub fine_count: usize,
    pub test_host: String,
    pub monitor_enabled: bool,
    pub monitor_interval_min: usize,
    pub export_format: ExportFormat,
    pub export_top_n: usize,
    pub export_domain: String,
    pub export_path: String,
    pub export_template: String,
    pub exit_sources: String,
    pub exit_source_urls: String,
    pub exit_targets: String,
    pub exit_fine_count: usize,
    pub exit_concurrency: usize,
    pub monitor_threshold_pct: usize,
    pub export_max_ms: usize,
    pub export_include_unverified: bool,
    /// Node UUID for export generation, persisted in the local
    /// SQLite settings (user request v0.6.8) so it survives restarts.
    /// Local db only: never uploaded, and the db is gitignored /
    /// never part of the repository sync.
    pub export_uuid: String,
    /// End-to-end probe (v0.7.0): node domain (empty = fall back to
    /// export domain / verification host), target host, concurrency,
    /// samples per combination. Persisted like every other setting.
    pub e2e_domain: String,
    pub e2e_target: String,
    pub e2e_concurrency: usize,
    pub e2e_samples: usize,
}

impl Settings {
    fn load(store: &DbHandle) -> Self {
        let parse_usize = |key: &str, default: usize| {
            store
                .get_setting_or(key, &default.to_string())
                .parse()
                .unwrap_or(default)
        };
        Self {
            network_label: store.get_setting_or("network_label", ""),
            candidate_count: parse_usize("candidate_count", 2000),
            concurrency: parse_usize("concurrency", 200),
            port: parse_usize("port", 443) as u16,
            top_n: parse_usize("top_n", 20),
            fine_count: parse_usize("fine_count", 100),
            test_host: store.get_setting_or("test_host", "www.cloudflare.com"),
            monitor_enabled: store.get_setting_or("monitor_enabled", "0") == "1",
            monitor_interval_min: parse_usize("monitor_interval_min", 30),
            export_format: ExportFormat::from_key(
                &store.get_setting_or("export_format", "edgetunnel"),
            ),
            export_top_n: parse_usize("export_top_n", 10),
            export_domain: store.get_setting_or("export_domain", ""),
            export_path: store.get_setting_or("export_path", "/"),
            export_template: store.get_setting_or("export_template", ""),
            exit_sources: store.get_setting_or("exit_sources", DEFAULT_EXIT_SOURCES),
            exit_source_urls: store.get_setting_or("exit_source_urls", ""),
            exit_targets: store.get_setting_or("exit_targets", DEFAULT_TARGETS),
            exit_fine_count: parse_usize("exit_fine_count", 20),
            exit_concurrency: parse_usize("exit_concurrency", 50),
            monitor_threshold_pct: parse_usize("monitor_threshold_pct", 30),
            export_max_ms: parse_usize("export_max_ms", 130),
            export_include_unverified: store.get_setting_or("export_include_unverified", "0")
                == "1",
            export_uuid: store.get_setting_or("export_uuid", ""),
            e2e_domain: store.get_setting_or("e2e_domain", ""),
            e2e_target: store.get_setting_or("e2e_target", DEFAULT_E2E_TARGET),
            // v0.7.2: default 4 (16 full-chain tunnels at once
            // throttled each other in the field). A stored legacy
            // 16 from the old default is capped once; the user can
            // raise it again in the UI afterwards.
            e2e_concurrency: {
                let stored = parse_usize("e2e_concurrency", 4);
                if store.get_setting_or("e2e_concurrency_v72", "0") != "1" && stored > 4 {
                    4
                } else {
                    stored
                }
            },
            e2e_samples: parse_usize("e2e_samples", 3),
        }
    }

    /// Fire-and-forget via the DB actor: never blocks the GUI thread.
    fn save(&self, store: &DbHandle) {
        let pairs: Vec<(String, String)> = vec![
            ("network_label".to_string(), self.network_label.clone()),
            (
                "candidate_count".to_string(),
                self.candidate_count.to_string(),
            ),
            ("concurrency".to_string(), self.concurrency.to_string()),
            ("port".to_string(), self.port.to_string()),
            ("top_n".to_string(), self.top_n.to_string()),
            ("fine_count".to_string(), self.fine_count.to_string()),
            ("test_host".to_string(), self.test_host.clone()),
            (
                "monitor_enabled".to_string(),
                if self.monitor_enabled { "1" } else { "0" }.to_string(),
            ),
            (
                "monitor_interval_min".to_string(),
                self.monitor_interval_min.to_string(),
            ),
            (
                "export_format".to_string(),
                self.export_format.key().to_string(),
            ),
            ("export_top_n".to_string(), self.export_top_n.to_string()),
            ("export_domain".to_string(), self.export_domain.clone()),
            ("export_path".to_string(), self.export_path.clone()),
            ("export_template".to_string(), self.export_template.clone()),
            ("exit_sources".to_string(), self.exit_sources.clone()),
            (
                "exit_source_urls".to_string(),
                self.exit_source_urls.clone(),
            ),
            ("exit_targets".to_string(), self.exit_targets.clone()),
            (
                "exit_fine_count".to_string(),
                self.exit_fine_count.to_string(),
            ),
            (
                "exit_concurrency".to_string(),
                self.exit_concurrency.to_string(),
            ),
            (
                "monitor_threshold_pct".to_string(),
                self.monitor_threshold_pct.to_string(),
            ),
            ("export_max_ms".to_string(), self.export_max_ms.to_string()),
            ("export_uuid".to_string(), self.export_uuid.clone()),
            ("e2e_domain".to_string(), self.e2e_domain.clone()),
            ("e2e_target".to_string(), self.e2e_target.clone()),
            (
                "e2e_concurrency".to_string(),
                self.e2e_concurrency.to_string(),
            ),
            ("e2e_samples".to_string(), self.e2e_samples.to_string()),
            ("e2e_concurrency_v72".to_string(), "1".to_string()),
            (
                "export_include_unverified".to_string(),
                if self.export_include_unverified {
                    "1"
                } else {
                    "0"
                }
                .to_string(),
            ),
        ];
        store.save_settings_async(pairs);
    }
}

/// Scan button state machine (G1 wires the real scan into Running).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Idle,
    Running,
    Cancelling,
}

/// Which background job is running (global progress system).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskKind {
    Entry,
    Exit,
    Optimize,
    Monitor,
    E2e,
}

impl TaskKind {
    fn label(self) -> &'static str {
        match self {
            TaskKind::Entry => "入口扫描",
            TaskKind::Exit => "出口测评",
            TaskKind::Optimize => "一键优化",
            TaskKind::Monitor => "监控复测",
            TaskKind::E2e => "端到端实测",
        }
    }
}

#[derive(Debug, Clone)]
struct PhaseState {
    label: String,
    done: usize,
    total: usize,
}

impl PhaseState {
    fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f32 / self.total as f32).clamp(0.0, 1.0)
        }
    }
}

/// Global task progress shown in the top bar on every page, plus
/// per-page segmented bars. Updated from job events (~100 ms batches).
struct TaskProgress {
    kind: TaskKind,
    phases: Vec<PhaseState>,
    current: usize,
    overall: f32,
    started: Instant,
}

impl TaskProgress {
    fn new(kind: TaskKind, phase_labels: &[&str]) -> Self {
        Self {
            kind,
            phases: phase_labels
                .iter()
                .map(|l| PhaseState {
                    label: l.to_string(),
                    done: 0,
                    total: 0,
                })
                .collect(),
            current: 0,
            overall: 0.0,
            started: Instant::now(),
        }
    }

    fn eta_text(&self) -> String {
        let elapsed = self.started.elapsed().as_secs_f64();
        if self.overall > 0.02 && self.overall < 1.0 {
            let remain = elapsed / self.overall as f64 - elapsed;
            format!("已用 {elapsed:.0}s · 预计剩余 {remain:.0}s")
        } else {
            format!("已用 {elapsed:.0}s")
        }
    }
}

pub struct RouteForgeApp {
    store: DbHandle,
    settings: Settings,
    page: Page,
    latest_run: Option<LatestRun>,
    status_note: String,
    /// Background tokio runtime; GUI thread only renders.
    #[allow(dead_code)]
    runtime: Option<WorkerRuntime>,
    job: Option<JobHandle>,
    scan_state: ScanState,
    progress: f32,
    /// Clearly-labelled sample rows, shown only before the first real scan.
    sample_rows: Vec<[String; 9]>,
    /// Real measured entries (streamed during a scan, loaded from SQLite
    /// on startup when a previous run exists).
    entry_rows: Vec<EntryMeasurement>,
    showing_sample: bool,
    scan_meta: String,
    last_summary: Option<ScanSummary>,
    /// Global task progress (top bar, every page).
    task: Option<TaskProgress>,
    job_kind: Option<TaskKind>,
    last_task_note: String,
    exit_rows: Vec<ExitMeasurement>,
    exit_meta: String,
    exit_showing_sample: bool,
    last_exit_summary: Option<ExitSummary>,
    pending_autostart: Option<String>,
    /// One-click optimize stage: 0 entry, 1 exit, 2 combine (G4).
    optimize_stage: Option<usize>,
    combinations: Vec<Combination>,
    combine_meta: String,
    /// End-to-end combination measurements (v0.7.0), streamed during
    /// a run and restored from `e2e_results` on startup.
    e2e_rows: Vec<E2eMeasurement>,
    e2e_meta: String,
    last_e2e_summary: Option<E2eSummary>,
    selected_e2e: Option<usize>,
    next_monitor_at: Option<Instant>,
    monitor_banner: Option<String>,
    monitor_logs: Vec<(String, String, String, bool)>,
    history_entry: Vec<(String, f64)>,
    history_combine: Vec<(String, f64)>,
    trend_combine: bool,
    entry_config_open: bool,
    exit_config_open: bool,
    selected_entry: Option<usize>,
    selected_exit: Option<usize>,
    selected_combo: Option<usize>,
    detail_entry: Option<usize>,
    detail_exit: Option<usize>,
    show_about: bool,
    show_criteria: bool,
    export_only_ip: Option<String>,
    toast: Option<(String, Instant)>,
    export_preview: String,
    export_preview_cache: String,
    export_preview_selection: String,
}

impl RouteForgeApp {
    pub fn new(store: DbHandle, start_page: Page, autostart: Option<String>) -> Self {
        let settings = Settings::load(&store);
        let latest_run = store.latest_run().ok().flatten();
        let runtime = WorkerRuntime::new()
            .map_err(|e| eprintln!("[routeforgers] worker runtime failed: {e}"))
            .ok();
        // 2000 labelled sample rows prove virtualized rendering stays smooth.
        let colos = ["NRT", "SIN", "ICN", "HKG"];
        let sample_rows = (1..=2000usize)
            .map(|i| {
                [
                    i.to_string(),
                    format!("172.64.{}.x", i % 250),
                    "443".to_string(),
                    format!("示例 {}ms", 30 + (i * 7) % 160),
                    format!("示例 {}ms", 45 + (i * 11) % 200),
                    format!("示例 {}ms", 60 + (i * 13) % 240),
                    format!("示例 {}MB/s", 5 + (i * 3) % 45),
                    colos[i % colos.len()].to_string(),
                    format!("示例 {}", 95usize.saturating_sub(i / 25)),
                ]
            })
            .collect();
        // Restore the most recent real scan from SQLite, if any.
        let (entry_rows, showing_sample, scan_meta) = match &latest_run {
            Some(run) => {
                let rows: Vec<EntryMeasurement> = store
                    .latest_entry_results(500)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| r.tcp_median_ms.is_some())
                    .map(|r| EntryMeasurement {
                        ip: r.ip,
                        port: r.port,
                        tcp_samples_ms: Vec::new(),
                        sample_errors: Vec::new(),
                        tcp_median_ms: r.tcp_median_ms,
                        tcp_p95_ms: r.tcp_p95_ms,
                        jitter_ms: None,
                        tls_ms: r.tls_ms,
                        http_ok: r.http_ok,
                        ws_ok: r.ws_ok,
                        ws_error: r.ws_error,
                        download_mbps: r.download_mbps,
                        colo: r.colo,
                        score: r.score,
                        fine_done: r.tls_ms.is_some() || r.error.is_some(),
                        alt_port_used: r.port != 443,
                        error: r.error,
                    })
                    .collect();
                if rows.is_empty() {
                    (rows, true, String::new())
                } else {
                    let meta = format!(
                        "实测数据 · {} · 网络标注：{}",
                        run.started_at,
                        if run.network_label.is_empty() {
                            "未标注"
                        } else {
                            &run.network_label
                        }
                    );
                    (rows, false, meta)
                }
            }
            None => (Vec::new(), true, String::new()),
        };
        // Restore most recent exit results, if any. Scores are
        // recomputed under the v0.6.8 suitability model so a stored
        // latency-based score cannot leak local latency into ranking.
        let exit_rows: Vec<ExitMeasurement> = store
            .latest_exit_results(200)
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                let mut m = ExitMeasurement {
                    host: r.host,
                    port: r.port,
                    label: r.label,
                    country_hint: r.country.clone(),
                    tcp_median_ms: r.tcp_median_ms,
                    tcp_p95_ms: r.tcp_p95_ms,
                    targets: r
                        .targets
                        .into_iter()
                        .map(|(host, median_ms, p95_ms, ok, attempts, error)| {
                            crate::probe_exit::TargetLatency {
                                host,
                                median_ms,
                                p95_ms,
                                ok_count: ok as usize,
                                attempts: attempts as usize,
                                error,
                            }
                        })
                        .collect(),
                    exit_ip: r.exit_ip,
                    exit_country: r.country,
                    colo: r.colo,
                    score: r.score,
                    fine_done: true,
                    error: r.error,
                };
                m.recompute_score();
                m
            })
            .collect();
        let exit_showing_sample = exit_rows.is_empty();
        let exit_meta = if exit_showing_sample {
            String::new()
        } else {
            match store.latest_run_of_kind("exit").ok().flatten() {
                Some(run) => format!(
                    "实测数据 · {} · 网络标注：{}",
                    run.started_at,
                    if run.network_label.is_empty() {
                        "未标注"
                    } else {
                        &run.network_label
                    }
                ),
                None => "实测数据 · 已从 SQLite 恢复最近一次出口测评".to_string(),
            }
        };
        let combinations: Vec<Combination> = store
            .latest_combinations(5)
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                // Recompute the estimate under the v0.6.8 model: a
                // stored pre-0.6.8 est_total_ms added local exit
                // latency and must not be shown again.
                let distance = crate::engine::region_distance_estimate_ms(
                    r.colo.as_deref(),
                    r.exit_country.as_deref(),
                );
                Combination {
                    entry_ip: r.entry_ip,
                    entry_port: r.entry_port,
                    colo: r.colo,
                    colo_note: None,
                    entry_median_ms: r.entry_median_ms,
                    entry_p95_ms: None,
                    exit_host: r.exit_host,
                    exit_country: r.exit_country,
                    exit_ip: r.exit_ip,
                    est_total_ms: r.entry_median_ms + distance.unwrap_or(0.0),
                    score: r.score,
                    bottleneck: "已从 SQLite 恢复；估算按入口实测 + 出口地区距离档位重算（非实测，本地出口延迟不计入），真端到端以节点实连为准".to_string(),
                }
            })
            .collect();
        let combine_meta = if combinations.is_empty() {
            String::new()
        } else {
            "已从 SQLite 恢复最近一次组合推荐（估算=入口实测+地区距离档位，非实测）".to_string()
        };
        let e2e_rows: Vec<E2eMeasurement> = store
            .latest_e2e_results(200)
            .unwrap_or_default()
            .into_iter()
            .map(|r| E2eMeasurement {
                entry_ip: r.entry_ip,
                entry_port: r.entry_port,
                colo: r.colo,
                proxyip: r.proxyip,
                proxy_country: r.proxy_country,
                phase: r.phase.clamp(0, 255) as u8,
                target_host: r.target_host,
                samples_ms: Vec::new(),
                median_ms: r.median_ms,
                p95_ms: r.p95_ms,
                steady_samples_ms: Vec::new(),
                steady_median_ms: r.steady_median_ms,
                steady_p95_ms: r.steady_p95_ms,
                priority_tier: 9,
                ok_count: r.ok_count.max(0) as usize,
                attempts: r.attempts.max(0) as usize,
                tcp_ms: r.tcp_ms,
                tls_ms: r.tls_ms,
                ws_ms: r.ws_ms,
                inner_ms: r.inner_ms,
                http_status: r.http_status.map(|v| v as u16),
                error: r.error,
            })
            .collect();
        let e2e_meta = if e2e_rows.is_empty() {
            String::new()
        } else {
            match store.latest_run_of_kind("e2e").ok().flatten() {
                Some(run) => format!(
                    "端到端实测数据 · {} · 网络标注：{}",
                    run.started_at,
                    if run.network_label.is_empty() {
                        "未标注"
                    } else {
                        &run.network_label
                    }
                ),
                None => "已从 SQLite 恢复最近一次端到端实测".to_string(),
            }
        };
        let (history_entry, history_combine) = store.history().unwrap_or_default();
        let monitor_logs = store.monitor_logs(12).unwrap_or_default();
        Self {
            store,
            settings,
            page: start_page,
            latest_run,
            status_note: String::new(),
            runtime,
            job: None,
            scan_state: ScanState::Idle,
            progress: 0.0,
            sample_rows,
            entry_rows,
            showing_sample,
            scan_meta,
            last_summary: None,
            task: None,
            job_kind: None,
            last_task_note: String::new(),
            exit_rows,
            exit_meta,
            exit_showing_sample,
            last_exit_summary: None,
            pending_autostart: autostart,
            optimize_stage: None,
            combinations,
            combine_meta,
            e2e_rows,
            e2e_meta,
            last_e2e_summary: None,
            selected_e2e: None,
            next_monitor_at: None,
            monitor_banner: None,
            monitor_logs,
            history_entry,
            history_combine,
            trend_combine: false,
            entry_config_open: false,
            exit_config_open: false,
            selected_entry: None,
            selected_exit: None,
            selected_combo: None,
            detail_entry: None,
            detail_exit: None,
            show_about: false,
            show_criteria: false,
            export_only_ip: None,
            toast: None,
            export_preview: String::new(),
            export_preview_cache: String::new(),
            export_preview_selection: String::new(),
        }
    }

    /// Drain background job events in one batch per frame; while a job runs,
    /// repaint at ~10 fps for progress instead of per-result. Updates the
    /// global task progress shown in the top bar on every page.
    fn poll_job_events(&mut self, ctx: &egui::Context) {
        if self.scan_state == ScanState::Idle {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let Some(job) = &self.job else { return };
        let mut dirty = false;
        let mut exit_dirty = false;
        let mut e2e_dirty = false;
        loop {
            match job.events.try_recv() {
                Ok(JobEvent::Note(note)) => {
                    self.status_note = note;
                }
                Ok(JobEvent::Progress { done, total }) => {
                    self.progress = if total > 0 {
                        done as f32 / total as f32
                    } else {
                        0.0
                    };
                    if let Some(task) = &mut self.task {
                        // During one-click optimize each stage owns a third.
                        task.overall = match (task.kind, self.optimize_stage) {
                            (TaskKind::Optimize, Some(stage)) => {
                                (stage as f32 + self.progress) / 3.0
                            }
                            _ => self.progress,
                        };
                    }
                }
                Ok(JobEvent::Phase {
                    index,
                    label,
                    done,
                    total,
                }) => {
                    if let Some(task) = &mut self.task {
                        // Optimize mode maps job phases into its 3 segments
                        // via the stage label instead of raw indices.
                        if task.kind == TaskKind::Optimize {
                            if let Some(stage) = self.optimize_stage {
                                if stage < task.phases.len() {
                                    task.current = stage;
                                    task.phases[stage].label = label;
                                    task.phases[stage].done = done;
                                    task.phases[stage].total = total;
                                }
                            }
                        } else if index < task.phases.len() {
                            task.current = index;
                            task.phases[index].label = label;
                            task.phases[index].done = done;
                            task.phases[index].total = total;
                        }
                    }
                }
                Ok(JobEvent::EntryMeasured(m)) => {
                    if let Some(slot) = self
                        .entry_rows
                        .iter_mut()
                        .find(|r| r.ip == m.ip && r.port == m.port)
                    {
                        *slot = *m;
                    } else {
                        self.entry_rows.push(*m);
                    }
                    dirty = true;
                }
                Ok(JobEvent::ExitMeasured(m)) => {
                    if let Some(slot) = self
                        .exit_rows
                        .iter_mut()
                        .find(|r| r.host == m.host && r.port == m.port)
                    {
                        *slot = *m;
                    } else {
                        self.exit_rows.push(*m);
                    }
                    exit_dirty = true;
                }
                Ok(JobEvent::Finished(summary)) => {
                    let verdict = match summary.best_median_ms {
                        Some(ms) if crate::engine::acceptance_pass(ms, summary.best_p95_ms) => {
                            format!("最优中位数 {ms:.0}ms ≤130 且 p95 <300，双达标")
                        }
                        Some(ms) => {
                            format!("最优中位数 {ms:.0}ms，未达标（须中位数≤130 且 p95<300）")
                        }
                        None => "无可用入口".to_string(),
                    };
                    self.status_note = format!(
                        "{}入口扫描完成：候选 {}，可用 {}，精测 {}，耗时 {:.1}s。{}（p95 {}）",
                        if summary.cancelled {
                            "已停止。"
                        } else {
                            ""
                        },
                        summary.total,
                        summary.ok,
                        summary.fine_done,
                        summary.elapsed_ms as f64 / 1000.0,
                        verdict,
                        summary
                            .best_p95_ms
                            .map(|v| format!("{v:.0}ms"))
                            .unwrap_or_else(|| "暂无".to_string()),
                    );
                    self.scan_meta = format!(
                        "实测数据 · {} · 网络标注：{} · {}",
                        summary.started_at,
                        if self.settings.network_label.is_empty() {
                            "未标注"
                        } else {
                            &self.settings.network_label
                        },
                        summary.source_note,
                    );
                    self.latest_run = Some(LatestRun {
                        id: 0,
                        started_at: summary.started_at.clone(),
                        kind: "entry".to_string(),
                        network_label: self.settings.network_label.clone(),
                        status: if summary.cancelled {
                            "cancelled".to_string()
                        } else {
                            "done".to_string()
                        },
                        best_tcp_median_ms: summary.best_median_ms,
                        best_tcp_p95_ms: summary.best_p95_ms,
                    });
                    self.last_task_note = format!(
                        "入口扫描 {} · 可用 {}/{} · {}",
                        summary.started_at, summary.ok, summary.total, verdict
                    );
                    let cancelled = summary.cancelled;
                    self.last_summary = Some(*summary);
                    dirty = true;
                    if self.optimize_stage == Some(0) && !cancelled {
                        // One-click optimize: chain into exit evaluation.
                        self.optimize_stage = Some(1);
                        self.job = None;
                        self.scan_state = ScanState::Idle;
                        self.start_exit_scan(true);
                    } else {
                        self.optimize_stage = None;
                        self.finish_task();
                    }
                    break;
                }
                Ok(JobEvent::ExitFinished(summary)) => {
                    self.status_note = format!(
                        "{}出口测评完成：候选 {}，可用 {}，精测 {}，耗时 {:.1}s。最优 {}（{}，评分 {}）",
                        if summary.cancelled { "已停止。" } else { "" },
                        summary.total,
                        summary.ok,
                        summary.fine_done,
                        summary.elapsed_ms as f64 / 1000.0,
                        summary.best_host.as_deref().unwrap_or("暂无"),
                        summary.best_country.as_deref().unwrap_or("未知"),
                        summary
                            .best_score
                            .map(|v| format!("{v:.0}"))
                            .unwrap_or_else(|| "暂无".to_string()),
                    );
                    self.exit_meta = format!(
                        "实测数据 · {} · 网络标注：{} · {}",
                        summary.started_at,
                        if self.settings.network_label.is_empty() {
                            "未标注"
                        } else {
                            &self.settings.network_label
                        },
                        summary.source_note,
                    );
                    self.last_task_note = format!(
                        "出口测评 {} · 可用 {}/{} · 最优 {}",
                        summary.started_at,
                        summary.ok,
                        summary.total,
                        summary.best_host.as_deref().unwrap_or("暂无")
                    );
                    let cancelled = summary.cancelled;
                    self.last_exit_summary = Some(*summary);
                    exit_dirty = true;
                    if self.optimize_stage == Some(1) && !cancelled {
                        self.optimize_stage = Some(2);
                        self.job = None;
                        self.scan_state = ScanState::Idle;
                        self.finish_optimize_combine();
                    } else {
                        self.optimize_stage = None;
                        self.finish_task();
                    }
                    break;
                }
                Ok(JobEvent::MonitorFinished(summary)) => {
                    let baseline = self
                        .latest_run
                        .as_ref()
                        .and_then(|r| r.best_tcp_median_ms)
                        .or_else(|| {
                            self.entry_rows
                                .iter()
                                .filter_map(|m| m.tcp_median_ms)
                                .fold(None, |acc: Option<f64>, v| {
                                    Some(acc.map_or(v, |a| a.min(v)))
                                })
                        });
                    let threshold = 1.0 + self.settings.monitor_threshold_pct as f64 / 100.0;
                    let degraded = match (summary.best_median_ms, baseline) {
                        (Some(now), Some(base)) => now > base * threshold && now > 130.0,
                        (None, Some(_)) => true,
                        _ => false,
                    };
                    let detail = format!(
                        "复测 {}/{} 可用（{:.1}s）· 最优 {} {} · 基线 {}",
                        summary.ok,
                        summary.checked,
                        summary.elapsed_ms as f64 / 1000.0,
                        summary.best_ip.as_deref().unwrap_or("暂无"),
                        summary
                            .best_median_ms
                            .map(|v| format!("{v:.0}ms"))
                            .unwrap_or_else(|| "暂无".into()),
                        baseline
                            .map(|v| format!("{v:.0}ms"))
                            .unwrap_or_else(|| "暂无".into())
                    );
                    self.store.log_monitor_async(
                        summary.started_at.clone(),
                        "retest".to_string(),
                        detail.clone(),
                        degraded,
                    );
                    if degraded {
                        self.monitor_banner = Some(format!(
                            "线路劣化提醒：{detail}，超过阈值 {}%。建议一键优化或生成新配置。",
                            self.settings.monitor_threshold_pct
                        ));
                    } else {
                        self.monitor_banner = None;
                    }
                    self.status_note = format!(
                        "{}监控复测完成：{detail}{}",
                        if summary.cancelled {
                            "已停止。"
                        } else {
                            ""
                        },
                        if degraded { "（已劣化）" } else { "" }
                    );
                    self.last_task_note = format!("监控复测 {} · {detail}", summary.started_at);
                    self.finish_task();
                    self.refresh_history();
                    break;
                }
                Ok(JobEvent::E2eMeasured(m)) => {
                    if let Some(slot) = self.e2e_rows.iter_mut().find(|r| {
                        r.entry_ip == m.entry_ip
                            && r.entry_port == m.entry_port
                            && r.proxyip == m.proxyip
                            && r.phase == m.phase
                    }) {
                        *slot = *m;
                    } else {
                        self.e2e_rows.push(*m);
                    }
                    e2e_dirty = true;
                }
                Ok(JobEvent::E2eFinished(summary)) => {
                    let baseline = self.best_e2e_baseline().and_then(|m| m.rank_ms());
                    let best_proxy = self.best_e2e_proxyip().and_then(|m| m.rank_ms());
                    let verdict = match (baseline, best_proxy) {
                        (Some(b), Some(px)) if b <= px => format!(
                            "Worker直连基线稳态最优 {b:.0}ms ≤ ProxyIP 稳态最优 {px:.0}ms：本轮直连不慢于指定 ProxyIP"
                        ),
                        (Some(b), Some(px)) => format!(
                            "ProxyIP 稳态最优 {px:.0}ms < Worker直连基线 {b:.0}ms：本轮指定 ProxyIP 更快"
                        ),
                        (Some(b), None) => {
                            format!("Worker直连基线稳态最优 {b:.0}ms（本轮无可用 ProxyIP 组合对比）")
                        }
                        (None, Some(px)) => {
                            format!("ProxyIP 稳态最优 {px:.0}ms（Worker直连基线本轮未通）")
                        }
                        (None, None) => "本轮无可用端到端组合".to_string(),
                    };
                    self.status_note = format!(
                        "{}端到端实测完成：组合 {}，可用 {}，耗时 {:.1}s。最优 {}（{}）。{}",
                        if summary.cancelled {
                            "已停止。"
                        } else {
                            ""
                        },
                        summary.total,
                        summary.ok,
                        summary.elapsed_ms as f64 / 1000.0,
                        summary
                            .best_median_ms
                            .map(|v| format!("{v:.0}ms"))
                            .unwrap_or_else(|| "暂无".to_string()),
                        summary.best_label.as_deref().unwrap_or("暂无"),
                        verdict,
                    );
                    self.e2e_meta = format!(
                        "端到端实测数据 · {} · 网络标注：{}",
                        summary.started_at,
                        if self.settings.network_label.is_empty() {
                            "未标注"
                        } else {
                            &self.settings.network_label
                        }
                    );
                    self.last_task_note = format!(
                        "端到端实测 {} · 可用 {}/{} · {}",
                        summary.started_at, summary.ok, summary.total, verdict
                    );
                    self.last_e2e_summary = Some(*summary);
                    e2e_dirty = true;
                    self.finish_task();
                    break;
                }
                Ok(JobEvent::Failed(msg)) => {
                    self.status_note = format!("任务失败：{msg}");
                    self.last_task_note = format!("任务失败：{msg}");
                    self.optimize_stage = None;
                    self.finish_task();
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.optimize_stage = None;
                    self.finish_task();
                    break;
                }
            }
        }
        if dirty {
            self.entry_rows.sort_by(|a, b| {
                b.score
                    .unwrap_or(f64::MIN)
                    .partial_cmp(&a.score.unwrap_or(f64::MIN))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        if e2e_dirty {
            sort_e2e_rows(&mut self.e2e_rows);
        }
        if exit_dirty {
            self.exit_rows.sort_by(|a, b| {
                b.score
                    .unwrap_or(f64::MIN)
                    .partial_cmp(&a.score.unwrap_or(f64::MIN))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
    }

    fn finish_task(&mut self) {
        self.refresh_history();
        self.scan_state = ScanState::Idle;
        self.job = None;
        self.job_kind = None;
        self.task = None;
        self.progress = 1.0;
    }

    /// Global cancel: same CancellationToken as per-page stop buttons.
    fn cancel_job(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.cancel();
        }
        self.optimize_stage = None;
        self.scan_state = ScanState::Cancelling;
    }

    fn start_entry_scan(&mut self) {
        self.start_entry_scan_inner(false);
    }

    fn start_entry_scan_inner(&mut self, in_optimize: bool) {
        // Persist whatever is currently typed (incl. verification host)
        // so one-click optimize uses the same domain the user sees.
        self.settings.test_host = crate::probe::normalize_host(&self.settings.test_host);
        self.save_settings();
        let Some(runtime) = &self.runtime else {
            self.status_note = "后台运行时不可用，无法扫描".to_string();
            return;
        };
        let params = EntryScanParams {
            candidate_count: self.settings.candidate_count,
            concurrency: self.settings.concurrency,
            port: self.settings.port,
            top_n: self.settings.top_n,
            fine_count: self.settings.fine_count,
            test_host: if self.settings.test_host.trim().is_empty() {
                "www.cloudflare.com".to_string()
            } else {
                self.settings.test_host.trim().to_string()
            },
        };
        self.entry_rows.clear();
        self.showing_sample = false;
        self.scan_meta = String::new();
        self.progress = 0.0;
        self.status_note = "正在拉取 IP 段…".to_string();
        self.job = Some(runtime.spawn_entry_scan(
            params,
            self.store.clone(),
            self.settings.network_label.clone(),
        ));
        self.scan_state = ScanState::Running;
        self.job_kind = Some(TaskKind::Entry);
        if !in_optimize {
            self.task = Some(TaskProgress::new(
                TaskKind::Entry,
                &["入口粗筛", "入口精测"],
            ));
        }
    }

    fn start_exit_scan(&mut self, in_optimize: bool) {
        let Some(runtime) = &self.runtime else {
            self.status_note = "后台运行时不可用，无法测评".to_string();
            return;
        };
        let params = ExitScanParams {
            sources_text: self.settings.exit_sources.clone(),
            source_urls: self.settings.exit_source_urls.clone(),
            targets: parse_targets(&self.settings.exit_targets),
            concurrency: self.settings.exit_concurrency,
            fine_count: self.settings.exit_fine_count,
        };
        self.exit_rows.clear();
        self.exit_showing_sample = false;
        self.exit_meta = String::new();
        self.progress = 0.0;
        self.status_note = "正在加载出口源…".to_string();
        self.job = Some(runtime.spawn_exit_scan(
            params,
            self.store.clone(),
            self.settings.network_label.clone(),
        ));
        self.scan_state = ScanState::Running;
        self.job_kind = Some(TaskKind::Exit);
        if !in_optimize {
            self.task = Some(TaskProgress::new(TaskKind::Exit, &["出口粗筛", "出口精测"]));
        }
    }

    /// One-click optimize (G4): entry -> exit -> combine, chained.
    fn start_optimize(&mut self) {
        self.optimize_stage = Some(0);
        self.task = Some(TaskProgress::new(
            TaskKind::Optimize,
            &["入口扫描", "出口测评", "组合计算"],
        ));
        self.start_entry_scan_inner(true);
    }

    fn finish_optimize_combine(&mut self) {
        if let Some(task) = &mut self.task {
            task.current = 2;
            task.overall = 1.0;
            if task.phases.len() > 2 {
                task.phases[2].done = 1;
                task.phases[2].total = 1;
            }
        }
        self.compute_combinations();
        self.optimize_stage = None;
        self.finish_task();
        self.page = Page::Combine;
        self.last_task_note = format!(
            "一键优化完成 · {} 个组合 · 最优估算 {}（入口实测+地区距离）",
            self.combinations.len(),
            self.combinations
                .first()
                .map(|c| format!("{:.0}ms", c.est_total_ms))
                .unwrap_or_else(|| "暂无".into())
        );
    }

    /// Effective node domain for the end-to-end probe: explicit e2e
    /// domain, else export domain, else a non-default verification
    /// host. Never guesses the user's real domain into defaults.
    fn e2e_effective_domain(&self) -> String {
        let explicit = crate::probe::normalize_host(&self.settings.e2e_domain);
        if !explicit.is_empty() {
            return explicit;
        }
        let export = crate::probe::normalize_host(&self.settings.export_domain);
        if !export.is_empty() {
            return export;
        }
        let test = crate::probe::normalize_host(&self.settings.test_host);
        if !test.is_empty() && test != "www.cloudflare.com" {
            return test;
        }
        String::new()
    }

    /// Best phase-1 combination overall (baseline included).
    fn best_e2e(&self) -> Option<&E2eMeasurement> {
        self.e2e_rows
            .iter()
            .filter(|m| m.phase == 1 && m.rank_ms().is_some())
            .min_by(|a, b| {
                a.adjusted_rank_ms()
                    .unwrap_or(f64::MAX)
                    .partial_cmp(&b.adjusted_rank_ms().unwrap_or(f64::MAX))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    /// Best baseline combination: no ProxyIP specified (path `/`).
    fn best_e2e_baseline(&self) -> Option<&E2eMeasurement> {
        self.e2e_rows
            .iter()
            .filter(|m| m.phase == 1 && m.proxyip.is_none() && m.rank_ms().is_some())
            .min_by(|a, b| {
                a.adjusted_rank_ms()
                    .unwrap_or(f64::MAX)
                    .partial_cmp(&b.adjusted_rank_ms().unwrap_or(f64::MAX))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    /// Best pinned-ProxyIP combination.
    fn best_e2e_proxyip(&self) -> Option<&E2eMeasurement> {
        self.e2e_rows
            .iter()
            .filter(|m| m.phase == 1 && m.proxyip.is_some() && m.rank_ms().is_some())
            .min_by(|a, b| {
                a.adjusted_rank_ms()
                    .unwrap_or(f64::MAX)
                    .partial_cmp(&b.adjusted_rank_ms().unwrap_or(f64::MAX))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    /// End-to-end true-connection run (v0.7.0): staged elimination,
    /// baseline (no ProxyIP) ranked alongside pinned ProxyIPs.
    fn start_e2e(&mut self) {
        if self.scan_state != ScanState::Idle {
            return;
        }
        let domain = self.e2e_effective_domain();
        if domain.is_empty() {
            self.status_note =
                "端到端实测需要节点域名：先在组合页填你的 edgetunnel 域名（或在导出页填域名后自动带入）"
                    .to_string();
            return;
        }
        if crate::probe_e2e::parse_uuid(&self.settings.export_uuid).is_none() {
            self.status_note =
                "端到端实测需要节点 UUID：先到配置导出页填入（只存本机数据库，重启自动回填）"
                    .to_string();
            self.page = Page::ConfigMonitor;
            return;
        }
        if self.showing_sample || self.entry_rows.is_empty() {
            self.status_note = "端到端实测需要先完成入口扫描".to_string();
            return;
        }
        let Some(runtime) = &self.runtime else {
            self.status_note = "后台运行时不可用，无法实测".to_string();
            return;
        };
        // Candidate entries (v0.7.1): explicit qualification tiers,
        // NOT raw score order — score mixes download/TLS and let
        // 190ms LAX entries crowd out 49ms HKG dual-pass entries.
        let entries = select_e2e_candidates(&self.entry_rows, 12);
        if entries.is_empty() {
            self.status_note = "没有可用入口候选：先重新扫描入口".to_string();
            return;
        }
        // Pinned exits: reachable ProxyIPs from the exit evaluation,
        // CN excluded (meaningless as a proxy exit), deduped, cap 8.
        // Empty is fine: the baseline still runs on its own.
        let mut proxyips: Vec<(String, Option<String>)> = Vec::new();
        for m in &self.exit_rows {
            if m.tcp_median_ms.is_none() || m.country() == Some("CN") {
                continue;
            }
            let host_port = format!("{}:{}", m.host, m.port);
            if proxyips.iter().any(|(h, _)| h == &host_port) {
                continue;
            }
            proxyips.push((host_port, m.country().map(|c| c.to_string())));
            if proxyips.len() >= 8 {
                break;
            }
        }
        self.settings.e2e_domain = domain.clone();
        self.settings.e2e_target = crate::probe::normalize_host(&self.settings.e2e_target);
        if self.settings.e2e_target.is_empty() {
            self.settings.e2e_target = DEFAULT_E2E_TARGET.to_string();
        }
        self.settings.e2e_concurrency = self.settings.e2e_concurrency.clamp(1, 16);
        self.settings.e2e_samples = self.settings.e2e_samples.clamp(1, 5);
        self.save_settings();
        let params = E2eParams {
            domain: domain.clone(),
            uuid: self.settings.export_uuid.clone(),
            target_host: self.settings.e2e_target.clone(),
            target_port: 443,
            samples: self.settings.e2e_samples,
            concurrency: self.settings.e2e_concurrency,
        };
        self.e2e_rows.clear();
        self.e2e_meta = String::new();
        self.selected_e2e = None;
        self.progress = 0.0;
        self.status_note = format!(
            "端到端实测启动：{} 个入口筛选 → Top 5 ×（Worker直连基线 + {} 个 ProxyIP）…",
            entries.len(),
            proxyips.len()
        );
        self.job = Some(runtime.spawn_e2e(
            params,
            entries,
            proxyips,
            self.store.clone(),
            self.settings.network_label.clone(),
        ));
        self.scan_state = ScanState::Running;
        self.job_kind = Some(TaskKind::E2e);
        self.task = Some(TaskProgress::new(
            TaskKind::E2e,
            &["入口端到端筛选", "入口×出口组合（含直连基线）"],
        ));
    }

    /// Export one measured combination: preselect its entry and pin
    /// the exit in the WS path (`/proxyip=host:port`, or `/` for the
    /// baseline), then jump to the export page as V2rayN format.
    fn export_e2e_row(&mut self, index: usize) {
        let Some(row) = self.e2e_rows.get(index).cloned() else {
            return;
        };
        if !self
            .entry_rows
            .iter()
            .any(|m| m.ip == row.entry_ip && m.port == row.entry_port)
        {
            self.status_note = format!(
                "入口 {}:{} 不在最近扫描结果中：重新扫描入口后再导出该组合",
                row.entry_ip, row.entry_port
            );
            return;
        }
        let domain = self.e2e_effective_domain();
        if !domain.is_empty() {
            self.settings.export_domain = domain;
        }
        self.settings.export_path = match &row.proxyip {
            Some(host_port) => match host_port.rsplit_once(':') {
                Some((host, port)) => proxyip_path(Some((host, port.parse().unwrap_or(443)))),
                None => proxyip_path(Some((host_port.as_str(), 443))),
            },
            None => proxyip_path(None),
        };
        self.settings.export_format = ExportFormat::V2rayN;
        self.export_only_ip = Some(row.entry_ip.clone());
        self.save_settings();
        self.status_note = format!(
            "已按端到端组合预选入口 {} → {}，导出路径 {}",
            row.entry_ip,
            row.exit_label(),
            self.settings.export_path
        );
        self.page = Page::ConfigMonitor;
    }

    /// Compute Top-5 combinations from current entry/exit rows and
    /// persist them (combine run in SQLite).
    fn compute_combinations(&mut self) {
        let has_verified = self.entry_rows.iter().any(|m| m.verified());
        let entries: Vec<EntryCand> = self
            .entry_rows
            .iter()
            .filter(|m| !has_verified || m.verified())
            .filter_map(|m| {
                m.tcp_median_ms.map(|median_ms| EntryCand {
                    ip: m.ip.clone(),
                    port: m.port,
                    colo: m.colo.clone(),
                    colo_note: colo_note(m),
                    median_ms,
                    p95_ms: m.tcp_p95_ms,
                    score: m.score.unwrap_or(0.0),
                })
            })
            .collect();
        let exits: Vec<ExitCand> = self
            .exit_rows
            .iter()
            .map(|m| ExitCand {
                host: m.host.clone(),
                port: m.port,
                country: m.country().map(|c| c.to_string()),
                exit_ip: m.exit_ip.clone(),
                tcp_median_ms: m.tcp_median_ms,
                target_median_ms: m.target_median_ms(),
                success_rate: m.success_rate(),
                score: m.score.unwrap_or(0.0),
            })
            .collect();
        self.combinations = combine(&entries, &exits, 5);
        if self.combinations.is_empty() {
            self.combine_meta =
                "暂无可组合数据：需要入口扫描结果 + 可达的出口（ProxyIP 本地探活有应答）"
                    .to_string();
            self.status_note = self.combine_meta.clone();
            return;
        }
        self.combine_meta = format!(
            "基于 {} 个入口 × {} 个出口计算 · 排序以入口实测为主，出口只评可达/目标成功率/地区（CN 重罚、HK 慎用）· 估算=入口实测+地区距离档位（非实测），本地出口延迟不计入，真端到端以节点实连为准",
            entries.len(),
            exits.len(),
        );
        let rows: Vec<CombinationRow> = self
            .combinations
            .iter()
            .enumerate()
            .map(|(i, c)| CombinationRow {
                entry_ip: c.entry_ip.clone(),
                entry_port: c.entry_port,
                colo: c.colo.clone(),
                entry_median_ms: c.entry_median_ms,
                exit_host: c.exit_host.clone(),
                exit_country: c.exit_country.clone(),
                exit_ip: c.exit_ip.clone(),
                est_total_ms: c.est_total_ms,
                score: c.score,
                bottleneck: c.bottleneck.clone(),
                rank: i as i64 + 1,
            })
            .collect();
        self.store.insert_combine_run_async(
            crate::runtime::utc_now_string(),
            self.settings.network_label.clone(),
            rows,
        );
        self.status_note = format!(
            "组合推荐已更新：Top {} 已写入 SQLite",
            self.combinations.len()
        );
    }

    /// Primary export entries (v0.6.3): verified (TLS+HTTP probe ok)
    /// AND dual acceptance gates pass (median <=130, p95 <300).
    /// Unverified or not-passing entries are excluded by default and
    /// only appear as a labelled secondary group when opted in.
    fn export_entries(&self) -> Vec<ExportEntry> {
        self.export_candidates(true)
    }

    fn export_unverified_entries(&self) -> Vec<ExportEntry> {
        if self.settings.export_include_unverified {
            self.export_candidates(false)
        } else {
            Vec::new()
        }
    }

    fn export_candidates(&self, primary: bool) -> Vec<ExportEntry> {
        if self.showing_sample {
            return Vec::new();
        }
        // Preselected entry (right-click "用此入口导出") is an explicit
        // user choice: export exactly that row even when it fails the
        // primary-group gates (verified + dual + WS). Field bug
        // v0.6.6: a dual-pass but unverified/WS-unknown preselected
        // entry was filtered out of both groups and the page wrongly
        // reported "暂无入口结果" right after a successful scan.
        if let Some(ip) = &self.export_only_ip {
            return if primary {
                preselected_export_entry(&self.entry_rows, ip)
                    .into_iter()
                    .collect()
            } else {
                Vec::new()
            };
        }
        let any_ws_ok = self.entry_rows.iter().any(|m| m.ws_ok == Some(true));
        let mut rows: Vec<&EntryMeasurement> = self
            .entry_rows
            .iter()
            .filter(|m| m.tcp_median_ms.is_some())
            .filter(|m| m.export_primary(any_ws_ok) == primary)
            .filter(|m| {
                m.tcp_median_ms
                    .is_some_and(|ms| ms <= self.settings.export_max_ms.max(1) as f64)
            })
            .filter(|m| self.export_only_ip.as_deref().is_none_or(|ip| ip == m.ip))
            .collect();
        rows.sort_by(|a, b| {
            a.tcp_median_ms
                .unwrap_or(f64::MAX)
                .partial_cmp(&b.tcp_median_ms.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        rows.into_iter()
            .take(if self.export_only_ip.is_some() {
                1
            } else {
                self.settings.export_top_n.max(1)
            })
            .map(|m| ExportEntry {
                ip: m.ip.clone(),
                port: m.port,
                colo: m.colo.clone(),
                tcp_median_ms: m.tcp_median_ms,
            })
            .collect()
    }

    /// Entries excluded from the primary export group: unverified
    /// and/or failing the dual acceptance gates.
    fn unverified_count(&self) -> usize {
        if self.showing_sample {
            return 0;
        }
        self.entry_rows
            .iter()
            .filter(|m| {
                let any_ws_ok = self.entry_rows.iter().any(|x| x.ws_ok == Some(true));
                m.tcp_median_ms.is_some() && !m.export_primary(any_ws_ok)
            })
            .count()
    }

    /// Grouped export text shared by config page and top menu.
    fn build_export_text(&self) -> Result<String, String> {
        let entries = self.export_entries();
        if entries.is_empty() {
            if let Some(ip) = &self.export_only_ip {
                return Err(format!(
                    "预选入口 {ip} 不在最近扫描结果中：重新扫描，或清除预选后按默认组导出"
                ));
            }
        }
        let unverified = self.export_unverified_entries();
        generate(self.settings.export_format, &entries, &self.export_params()).map(|text| {
            if unverified.is_empty() {
                text
            } else {
                match generate(
                    self.settings.export_format,
                    &unverified,
                    &self.export_params(),
                ) {
                    Ok(extra) => format!(
                        "# 已验证+双达标+WS 通过入口（探活通过，中位数≤130ms 且 p95<300ms）\n{text}\n# 未验证/未达标/WS 未通过入口（可能连不上或不稳定，谨慎使用）\n{extra}"
                    ),
                    Err(_) => text,
                }
            }
        })
    }

    fn export_params(&self) -> ExportParams {
        ExportParams {
            domain: self.settings.export_domain.clone(),
            uuid: self.settings.export_uuid.clone(),
            path: self.settings.export_path.clone(),
            template: self.settings.export_template.clone(),
        }
    }

    fn refresh_history(&mut self) {
        if let Ok((entry, combine)) = self.store.history() {
            self.history_entry = entry;
            self.history_combine = combine;
        }
        if let Ok(logs) = self.store.monitor_logs(12) {
            self.monitor_logs = logs;
        }
    }

    /// Scheduled monitor: while enabled and idle, re-test current best
    /// entries every interval. Countdown shown on the config page.
    fn monitor_tick(&mut self, ctx: &egui::Context) {
        if !self.settings.monitor_enabled {
            self.next_monitor_at = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
        if self.scan_state != ScanState::Idle || self.entry_rows.is_empty() || self.showing_sample {
            return;
        }
        let interval =
            std::time::Duration::from_secs((self.settings.monitor_interval_min.max(1) * 60) as u64);
        match self.next_monitor_at {
            None => self.next_monitor_at = Some(Instant::now() + interval),
            Some(at) if Instant::now() >= at => {
                self.next_monitor_at = None;
                self.start_monitor();
            }
            _ => {}
        }
    }

    fn start_monitor(&mut self) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let candidates: Vec<EntryCandidate> = self
            .entry_rows
            .iter()
            .filter(|m| m.tcp_median_ms.is_some())
            .take(20)
            .map(|m| EntryCandidate {
                ip: m.ip.clone(),
                port: m.port,
            })
            .collect();
        if candidates.is_empty() {
            self.status_note = "监控复测需要先有入口扫描结果".to_string();
            return;
        }
        self.progress = 0.0;
        self.status_note = format!("监控复测 {} 个入口…", candidates.len());
        self.job = Some(runtime.spawn_monitor_retest(candidates));
        self.scan_state = ScanState::Running;
        self.job_kind = Some(TaskKind::Monitor);
        self.task = Some(TaskProgress::new(TaskKind::Monitor, &["入口复测"]));
    }

    fn save_settings(&self) {
        self.settings.save(&self.store);
    }
}

/// Rank end-to-end rows: phase-1 matrix first, successful before
/// failed, fastest median first. The baseline (no ProxyIP) ranks in
/// the same order as pinned ProxyIPs — same metric, same table.
fn sort_e2e_rows(rows: &mut [E2eMeasurement]) {
    rows.sort_by(|a, b| {
        b.phase.cmp(&a.phase).then_with(|| {
            a.adjusted_rank_ms()
                .is_none()
                .cmp(&b.adjusted_rank_ms().is_none())
                .then_with(|| {
                    a.adjusted_rank_ms()
                        .unwrap_or(f64::MAX)
                        .partial_cmp(&b.adjusted_rank_ms().unwrap_or(f64::MAX))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        })
    });
}

/// Qualification tier for end-to-end candidates (lower = stronger).
fn e2e_priority_tier(m: &crate::probe::EntryMeasurement, any_ws_ok: bool) -> u8 {
    if m.export_primary(any_ws_ok) {
        0
    } else if m.verified() && m.acceptance_pass() {
        1
    } else if m.verified() && m.ws_ok == Some(true) {
        2
    } else if m.verified() {
        3
    } else if m.acceptance_pass() {
        4
    } else {
        5
    }
}

/// Pick screening candidates: tier first, then entry TCP median,
/// p95, score. A verified+dual 49ms entry therefore always enters
/// the pool ahead of a verified 190ms far-colo entry (v0.7.1).
fn select_e2e_candidates(
    rows: &[crate::probe::EntryMeasurement],
    limit: usize,
) -> Vec<E2eCandidate> {
    let has_verified = rows.iter().any(|m| m.verified());
    let any_ws_ok = rows.iter().any(|m| m.ws_ok == Some(true));
    let mut pool: Vec<&crate::probe::EntryMeasurement> = rows
        .iter()
        .filter(|m| m.tcp_median_ms.is_some())
        .filter(|m| !has_verified || m.verified())
        .collect();
    pool.sort_by(|a, b| {
        e2e_priority_tier(a, any_ws_ok)
            .cmp(&e2e_priority_tier(b, any_ws_ok))
            .then_with(|| {
                a.tcp_median_ms
                    .unwrap_or(f64::MAX)
                    .partial_cmp(&b.tcp_median_ms.unwrap_or(f64::MAX))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                a.tcp_p95_ms
                    .unwrap_or(f64::MAX)
                    .partial_cmp(&b.tcp_p95_ms.unwrap_or(f64::MAX))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                b.score
                    .unwrap_or(f64::MIN)
                    .partial_cmp(&a.score.unwrap_or(f64::MIN))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    pool.into_iter()
        .take(limit)
        .map(|m| E2eCandidate {
            entry_ip: m.ip.clone(),
            entry_port: m.port,
            colo: m.colo.clone(),
            proxyip: None,
            proxy_country: None,
            phase: 0,
            entry_median_ms: m.tcp_median_ms,
            entry_p95_ms: m.tcp_p95_ms,
            priority_tier: e2e_priority_tier(m, any_ws_ok),
        })
        .collect()
}

/// Design-system visuals. Built once and installed for BOTH egui themes:
/// egui keeps separate dark/light styles and follows the OS theme by
/// default, so writing only the "current" style (set_visuals) left the
/// light style untouched — on a light-mode Windows desktop the menu bar,
/// popups, text edits and selectable labels flipped to default white
/// while explicitly-framed panels stayed dark (v0.6.1 field report).
/// Locking the theme to Dark plus installing the same visuals for both
/// slots makes the UI identical regardless of the OS setting.
fn design_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_APP;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.text_edit_bg_color = Some(BG_INPUT);
    visuals.weak_text_color = Some(TEXT_MUTED);
    visuals.weak_text_alpha = 0.75;
    visuals.faint_bg_color = BG_CARD;
    visuals.code_bg_color = BG_INPUT;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = BG_SELECTED;
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT2);
    visuals.override_text_color = Some(TEXT);
    visuals.window_corner_radius = egui::CornerRadius::same(RADIUS_CARD);
    visuals.menu_corner_radius = egui::CornerRadius::same(10);
    visuals.window_stroke = egui::Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.window_highlight_topmost = false;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = Color32::from_rgb(0xFF, 0x7A, 0x90);
    visuals.disabled_alpha = 0.55;
    visuals.text_cursor.stroke = egui::Stroke::new(1.5_f32, ACCENT);
    let shadow = egui::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    // Panels must not cast the window shadow: offset+blur painted a
    // thick black band under the menu/top bars (v0.6.5 field shot).
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = shadow;
    // Widget states: rest / hover / pressed / open, clearly separated.
    // Menu buttons, popup items, checkboxes, selectable labels, sliders
    // and scroll-bar handles all read from these five states.
    let w = &mut visuals.widgets;
    w.noninteractive.bg_fill = BG_CARD;
    w.noninteractive.weak_bg_fill = BG_CARD;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER_SOFT);
    w.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    w.noninteractive.corner_radius = egui::CornerRadius::same(RADIUS_CTRL);
    w.inactive.bg_fill = Color32::from_rgb(0x24, 0x2C, 0x5E);
    w.inactive.weak_bg_fill = Color32::from_rgb(0x1E, 0x25, 0x52);
    w.inactive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    w.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    w.inactive.corner_radius = egui::CornerRadius::same(RADIUS_CTRL);
    w.hovered.bg_fill = BG_HOVER;
    w.hovered.weak_bg_fill = BG_HOVER;
    w.hovered.bg_stroke = egui::Stroke::new(1.5_f32, ACCENT);
    w.hovered.fg_stroke = egui::Stroke::new(1.5_f32, Color32::WHITE);
    w.hovered.corner_radius = egui::CornerRadius::same(RADIUS_CTRL);
    w.active.bg_fill = BG_SELECTED;
    w.active.weak_bg_fill = BG_SELECTED;
    w.active.bg_stroke = egui::Stroke::new(1.5_f32, ACCENT2);
    w.active.fg_stroke = egui::Stroke::new(1.5_f32, Color32::WHITE);
    w.active.corner_radius = egui::CornerRadius::same(RADIUS_CTRL);
    w.open.bg_fill = BG_HOVER;
    w.open.weak_bg_fill = BG_HOVER;
    w.open.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    w.open.fg_stroke = egui::Stroke::new(1.0_f32, Color32::WHITE);
    w.open.corner_radius = egui::CornerRadius::same(RADIUS_CTRL);
    visuals
}

pub fn apply_theme(ctx: &egui::Context) {
    // Never follow the OS light/dark setting: this app has one theme.
    ctx.set_theme(egui::Theme::Dark);
    // Install for both slots anyway, so even if the preference is ever
    // reset the light slot renders the same design system, not defaults.
    ctx.set_visuals_of(egui::Theme::Dark, design_visuals());
    ctx.set_visuals_of(egui::Theme::Light, design_visuals());

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(SP3, SP2);
        style.spacing.button_padding = egui::vec2(SP4, SP2);
        style.spacing.window_margin = egui::Margin::same(14);
        style.spacing.menu_margin = egui::Margin::same(8);
        style.spacing.interact_size = egui::vec2(48.0, 26.0);
        style.spacing.slider_width = 260.0;
        style.spacing.slider_rail_height = 6.0;
        style.spacing.combo_width = 180.0;
        style.spacing.icon_width = 18.0;
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating_width = 4.0;
        style.spacing.scroll.foreground_color = false;
        style
            .text_styles
            .insert(egui::TextStyle::Heading, heading_font(FONT_PAGE));
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(FONT_BODY));
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::proportional(FONT_BODY),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::proportional(FONT_SMALL),
        );
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, egui::FontId::monospace(14.0));
    });
}

// ---------- shared building blocks (tokens only) ----------

fn panel<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(egui::CornerRadius::same(RADIUS_CARD))
        .inner_margin(egui::Margin::same(PANEL_PAD))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(heading_font(FONT_SECTION))
            .color(TEXT),
    );
}

/// Entry funnel counts (v0.6.5): where candidates drop out, so a
/// scan that ends with one usable entry explains itself instead of
/// looking like "nothing found".
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Funnel {
    coarse_ok: usize,
    fine: usize,
    verified: usize,
    ws_ok: usize,
    dual_pass: usize,
    verified_dual: usize,
    /// Verified + dual + WS gate = default export group size. Can be
    /// smaller than verified_dual when one entry's WS probe failed
    /// or is unknown while others proved WS (field question v0.6.8:
    /// funnel 3 vs export preview 2).
    export_primary: usize,
    tls_reset: usize,
}

fn entry_funnel(rows: &[EntryMeasurement]) -> Funnel {
    let mut f = Funnel::default();
    for m in rows {
        if m.tcp_median_ms.is_some() {
            f.coarse_ok += 1;
        }
        if m.fine_done {
            f.fine += 1;
        }
        if m.verified() {
            f.verified += 1;
        }
        if m.ws_ok == Some(true) {
            f.ws_ok += 1;
        }
        if m.acceptance_pass() {
            f.dual_pass += 1;
        }
        if m.verified() && m.acceptance_pass() {
            f.verified_dual += 1;
        }
        if m.fine_done && !m.verified() && m.error.as_deref().is_some_and(|e| e.contains("reset")) {
            f.tls_reset += 1;
        }
    }
    let any_ws_ok = rows.iter().any(|m| m.ws_ok == Some(true));
    f.export_primary = rows.iter().filter(|m| m.export_primary(any_ws_ok)).count();
    f
}

impl Funnel {
    fn line(&self) -> String {
        format!(
            "漏斗：粗筛可用 {} → 精测 {} → 已验证 {} → WS 通过 {} → 双达标 {}（已验证+双达标 {}，导出主组 {}）",
            self.coarse_ok,
            self.fine,
            self.verified,
            self.ws_ok,
            self.dual_pass,
            self.verified_dual,
            self.export_primary
        )
    }

    /// SNI-interference diagnosis: most fine probes TLS-reset for
    /// this verification host (field shape 2026-12-26: fast entries
    /// all reset, only a slow one passed).
    fn reset_diagnosis(&self, host: &str) -> Option<String> {
        if self.fine >= 10 && self.tls_reset * 2 >= self.fine {
            Some(format!(
                "诊断：精测 {} 个里 {} 个 TLS 被重置，验证域名 {host} 的 SNI 疑似被干扰（快入口全灭、慢入口偶通是典型形状）。已自动复测备用端口 8443/2053/2083/2087/2096；仍不行可换 www.cloudflare.com 对照验证（通则坐实域名 SNI 问题），或换域名/换时段重扫。",
                self.fine, self.tls_reset
            ))
        } else {
            None
        }
    }
}

/// Amber guidance banner (next steps / diagnosis), full width.
fn warn_banner(ui: &mut egui::Ui, text: &str) {
    let width = ui.available_width();
    egui::Frame::new()
        .fill(WARN_BG)
        .stroke(egui::Stroke::new(1.0_f32, WARN_BORDER))
        .corner_radius(egui::CornerRadius::same(RADIUS_CTRL))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(width - 24.0);
            ui.label(RichText::new(text).size(14.0).color(WARN));
        });
    ui.add_space(SP3);
}

fn sample_banner(ui: &mut egui::Ui, text: &str) {
    let width = ui.available_width();
    egui::Frame::new()
        .fill(WARN_BG)
        .stroke(egui::Stroke::new(1.0_f32, WARN_BORDER))
        .corner_radius(egui::CornerRadius::same(RADIUS_CTRL))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(width - 24.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("示例").size(FONT_SMALL).strong().color(WARN));
                ui.label(RichText::new(text).size(14.0).color(WARN));
            });
        });
    ui.add_space(SP3);
}

/// Primary call-to-action. Disabled state stays readable but clearly inert.
fn primary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let (fill, fg) = if enabled {
        (PRIMARY_FILL, Color32::WHITE)
    } else {
        (
            Color32::from_rgb(0x2E, 0x35, 0x63),
            Color32::from_rgb(0xA8, 0xB2, 0xD8),
        )
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(16.0).color(fg))
            .fill(fill)
            .stroke(egui::Stroke::new(
                1.0_f32,
                if enabled { ACCENT2 } else { BORDER_SOFT },
            ))
            .corner_radius(egui::CornerRadius::same(10))
            .min_size(egui::vec2(196.0, 38.0)),
    )
}

fn secondary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    // Explicit deep fill + light text in every state (v0.6.1 contrast fix:
    // the default weak fill rendered pale with washed-out text on Windows).
    let (fill, fg, border) = if enabled {
        (SECONDARY_FILL, SECONDARY_FG, BORDER)
    } else {
        (
            SECONDARY_FILL_DISABLED,
            Color32::from_rgb(0x8B, 0x96, 0xC4),
            BORDER_SOFT,
        )
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(FONT_BODY).color(fg))
            .fill(fill)
            .stroke(egui::Stroke::new(1.0_f32, border))
            .corner_radius(egui::CornerRadius::same(10))
            .min_size(egui::vec2(92.0, 38.0)),
    )
}

/// Small expand/collapse toggle for page configuration areas.
fn config_toggle(ui: &mut egui::Ui, open: bool) -> egui::Response {
    secondary_button(
        ui,
        if open {
            "收起配置 −"
        } else {
            "展开配置 +"
        },
        true,
    )
}

/// One table cell with fixed width and explicit alignment, so header and
/// data columns always line up. Painted directly: layout-based allocation
/// shrinks left-aligned cells to content width and breaks the grid.
fn cell(
    ui: &mut egui::Ui,
    width: f32,
    align: Align,
    text: &str,
    color: Color32,
    size: f32,
    strong: bool,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, ROW_H), egui::Sense::hover());
    let font = if strong {
        heading_font(size)
    } else {
        egui::FontId::proportional(size)
    };
    let (pos, anchor) = match align {
        Align::Min => (
            egui::pos2(rect.left(), rect.center().y),
            egui::Align2::LEFT_CENTER,
        ),
        Align::Center => (rect.center(), egui::Align2::CENTER_CENTER),
        Align::Max => (
            egui::pos2(rect.right(), rect.center().y),
            egui::Align2::RIGHT_CENTER,
        ),
    };
    // Clip to the cell so long hosts never overlap the next column.
    ui.painter()
        .with_clip_rect(rect.expand2(egui::vec2(2.0, 0.0)))
        .text(pos, anchor, text, font, color);
}

/// Fixed-width form label, left-aligned, vertically centered with controls.
fn form_label(ui: &mut egui::Ui, width: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, CTRL_H), egui::Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(FONT_BODY),
        TEXT_MUTED,
    );
}

/// The single progress-bar component (v0.6.5): top bar, per-page
/// segmented bars and the dashboard task card all render through here,
/// so height, radius, track and fill never drift apart again.
fn progress_bar(ui: &mut egui::Ui, width: f32, fraction: f32, fill: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, PROGRESS_H), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, PROGRESS_RADIUS, PROGRESS_TRACK);
    let frac = fraction.clamp(0.0, 1.0);
    if frac > 0.0 {
        let fill_rect = egui::Rect::from_min_size(
            rect.min,
            egui::vec2((rect.width() * frac).max(PROGRESS_H), rect.height()),
        );
        painter.rect_filled(fill_rect, PROGRESS_RADIUS, fill);
    }
}

fn segmented_progress(ui: &mut egui::Ui, phases: &[PhaseState], current: usize) {
    if phases.is_empty() {
        return;
    }
    let n = phases.len() as f32;
    let gap = SP3;
    let seg_w = ((ui.available_width() - gap * (n - 1.0)) / n).max(120.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (i, phase) in phases.iter().enumerate() {
            let done_phase = i < current || (phase.total > 0 && phase.done >= phase.total);
            let is_current = i == current && !done_phase;
            let (label_color, bar_color) = if done_phase {
                (ACCENT, ACCENT)
            } else if is_current {
                (TEXT, ACCENT2)
            } else {
                (TEXT_FAINT, BORDER_SOFT)
            };
            ui.vertical(|ui| {
                ui.set_width(seg_w);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}{}",
                            if done_phase { "已完成 · " } else { "" },
                            phase.label
                        ))
                        .size(13.5)
                        .strong()
                        .color(label_color),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if phase.total > 0 {
                                format!(
                                    "{}/{} · {:.0}%",
                                    phase.done,
                                    phase.total,
                                    phase.fraction() * 100.0
                                )
                            } else {
                                "待开始".to_string()
                            })
                            .size(FONT_SMALL)
                            .color(TEXT_MUTED),
                        );
                    });
                });
                ui.add_space(SP1);
                let frac = if done_phase { 1.0 } else { phase.fraction() };
                progress_bar(ui, seg_w, frac, bar_color);
            });
        }
    });
}

fn stat_card(ui: &mut egui::Ui, title: &str, value: &str, sub: &str, accent: Color32) {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(egui::CornerRadius::same(RADIUS_CARD))
        .inner_margin(egui::Margin::same(PANEL_PAD))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            // Equal-height cards (v0.6.5): fixed title/value/sub slots,
            // so a two-line sub never stretches one card taller.
            ui.set_min_height(92.0);
            ui.vertical(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 16.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(RichText::new(title).size(13.0).color(TEXT_MUTED));
                    },
                );
                ui.add_space(SP2);
                // Fixed-height value slot: big numbers share one baseline
                // across cards regardless of glyph shape.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 34.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(value)
                                .font(heading_font(FONT_BIG))
                                .color(accent),
                        );
                    },
                );
                ui.add_space(SP1);
                // Fixed two-line sub slot with truncation: same height
                // whether the sub is one line or two.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 30.0),
                    Layout::left_to_right(Align::Min),
                    |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(sub).size(FONT_SMALL).color(TEXT_MUTED))
                                .truncate(),
                        );
                    },
                );
            });
        });
}

fn fmt_ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.0}ms"))
        .unwrap_or_else(|| "—".to_string())
}

/// Short Chinese label for a fine-probe failure classification.
fn error_short(error: Option<&str>) -> &'static str {
    match error {
        Some(e) if e.contains("timeout") => "超时",
        Some(e) if e.contains("reset") => "重置",
        Some(e) if e.contains("cert") => "证书",
        Some(e) if e.contains("refused") => "拒绝",
        Some(e) if e.contains("unreachable") => "不可达",
        Some(e) if e.contains("no-colo") => "无colo",
        Some(e) if e.contains("http") => "HTTP",
        Some(_) => "失败",
        None => "—",
    }
}

/// Why an entry's colo is unknown, as a short label (None when known
/// or not yet fine-probed). Shown in the entry table, dashboard and
/// combination cards instead of a bare unknown (v0.6.2).
fn colo_note(m: &EntryMeasurement) -> Option<String> {
    match m.colo.as_deref() {
        Some(c) if !c.is_empty() && c != "UNK" => None,
        _ if m.fine_done => Some(error_short(m.error.as_deref()).to_string()),
        _ => None,
    }
}

fn entry_row_strings(rank: usize, m: &EntryMeasurement) -> [String; 9] {
    let tls = match m.tls_ms {
        Some(v) => format!("{v:.0}ms"),
        None if m.fine_done => error_short(m.error.as_deref()).to_string(),
        None => "未测".to_string(),
    };
    let download = match m.download_mbps {
        Some(v) => format!("{v:.1}MB/s"),
        None if m.fine_done && m.tls_ms.is_some() => error_short(m.error.as_deref()).to_string(),
        None => "未测".to_string(),
    };
    let colo = match m.colo.as_deref() {
        Some(c) if !c.is_empty() && c != "UNK" => c.to_string(),
        _ if m.fine_done => format!("UNK·{}", error_short(m.error.as_deref())),
        _ => "未测".to_string(),
    };
    [
        rank.to_string(),
        m.ip.clone(),
        m.port.to_string(),
        fmt_ms(m.tcp_median_ms),
        fmt_ms(m.tcp_p95_ms),
        tls,
        download,
        colo,
        match m.score {
            Some(s) if m.acceptance_pass() => format!("{s:.0} 达标"),
            Some(s) => format!("{s:.0} 未达标"),
            None => "—".to_string(),
        },
    ]
}

/// Left-click selection toggle: click selected row again to clear.
/// Resolve a preselected entry IP against the latest scan rows
/// (in-memory; restored from SQLite on startup). No primary-group
/// filtering: the user explicitly picked this entry.
fn preselected_export_entry(rows: &[EntryMeasurement], ip: &str) -> Option<ExportEntry> {
    rows.iter().find(|m| m.ip == ip).map(|m| ExportEntry {
        ip: m.ip.clone(),
        port: m.port,
        colo: m.colo.clone(),
        tcp_median_ms: m.tcp_median_ms,
    })
}

fn toggle_selection(current: Option<usize>, clicked: usize) -> Option<usize> {
    if current == Some(clicked) {
        None
    } else {
        Some(clicked)
    }
}

/// Copy payloads for an entry row context menu.
fn entry_copy_texts(ip: &str, port: u16, colo: Option<&str>) -> (String, String, String) {
    (
        ip.to_string(),
        format!("{ip}:{port}"),
        format!("{ip}:{port}#{}", colo.unwrap_or("CF")),
    )
}

fn combo_summary_text(c: &Combination) -> String {
    format!(
        "组合：入口 {}:{}（落地 {}，中位数 {:.0}ms，p95 {}，{}）→ 出口 {}（{}）· 估算 {:.0}ms（入口实测+地区距离档位，非实测）· 综合评分 {:.0}",
        c.entry_ip,
        c.entry_port,
        c.colo.as_deref().unwrap_or("UNK"),
        c.entry_median_ms,
        c.entry_p95_ms
            .map(|v| format!("{v:.0}ms"))
            .unwrap_or_else(|| "暂无".to_string()),
        if crate::engine::acceptance_pass(c.entry_median_ms, c.entry_p95_ms) {
            "双达标"
        } else {
            "未达标"
        },
        c.exit_host,
        c.exit_country.as_deref().unwrap_or("未知"),
        c.est_total_ms,
        c.score
    )
}

impl eframe::App for RouteForgeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(what) = self.pending_autostart.take() {
            match what.as_str() {
                "entry" => self.start_entry_scan(),
                "exit" => self.start_exit_scan(false),
                "optimize" => self.start_optimize(),
                _ => {}
            }
        }
        self.monitor_tick(ctx);
        self.poll_job_events(ctx);
        self.menu_bar(ctx);
        self.top_bar(ctx);
        self.side_nav(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_APP)
                    .inner_margin(egui::Margin::symmetric(PAGE_PAD_X as i8, PAGE_PAD_Y as i8)),
            )
            .show(ctx, |ui| {
                // Page header: accent bar + title + subtitle, one rhythm.
                ui.horizontal(|ui| {
                    let (bar, _) =
                        ui.allocate_exact_size(egui::vec2(5.0, 38.0), egui::Sense::hover());
                    ui.painter().rect_filled(bar, 2.5, ACCENT);
                    ui.add_space(SP2);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(self.page.title())
                                .font(heading_font(FONT_PAGE))
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(self.page.subtitle())
                                .size(13.5)
                                .color(TEXT_MUTED),
                        );
                    });
                });
                ui.add_space(SP3);
                // Data pages manage their own scroll area so tables/cards
                // fill all remaining height (v0.6.1); dashboard/config
                // keep a page scroll.
                match self.page {
                    Page::Dashboard | Page::ConfigMonitor => {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| match self.page {
                                Page::Dashboard => self.page_dashboard(ui),
                                _ => self.page_config(ui),
                            });
                    }
                    Page::EntryScan => self.page_entry(ui),
                    Page::ExitTest => self.page_exit(ui),
                    Page::Combine => self.page_combine(ui),
                }
                self.detail_windows(ctx);
                self.help_windows(ctx);
                self.toast_overlay(ctx);
            });
    }
}

impl RouteForgeApp {
    /// Copy to clipboard with a transient toast (visible on every page).
    fn copy_with_toast(&mut self, ctx: &egui::Context, text: String, what: &str) {
        ctx.copy_text(text);
        self.toast = Some((format!("已复制{what}"), Instant::now()));
        self.status_note = format!("已复制{what}");
    }

    fn toast_overlay(&mut self, ctx: &egui::Context) {
        let Some((msg, at)) = &self.toast else {
            return;
        };
        if at.elapsed() > std::time::Duration::from_millis(2600) {
            self.toast = None;
            return;
        }
        let msg = msg.clone();
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        egui::Area::new(egui::Id::new("copy_toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -28.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(BG_SELECTED)
                    .stroke(egui::Stroke::new(1.0_f32, ACCENT))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(16, 9))
                    .show(ui, |ui| {
                        ui.label(RichText::new(msg).size(14.0).strong().color(TEXT));
                    });
            });
    }

    /// Entry/exit detail popups (right-click 查看详情).
    fn detail_windows(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.detail_entry {
            if let Some(m) = self.entry_rows.get(i).cloned() {
                let mut open = true;
                egui::Window::new(format!("入口详情 · {}", m.ip))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.set_min_width(320.0);
                        let rows = [
                            (
                                "入口",
                                if m.alt_port_used {
                                    format!("{}:{}（备用端口，443 被重置后复测通过）", m.ip, m.port)
                                } else {
                                    format!("{}:{}", m.ip, m.port)
                                },
                            ),
                            ("落地 colo", m.colo.clone().unwrap_or_else(|| "UNK".into())),
                            (
                                "已验证",
                                match (m.verified(), m.ws_ok) {
                                    (true, Some(true)) => {
                                        "是（TLS+HTTP+WebSocket 探活通过）".into()
                                    }
                                    (true, Some(false)) => format!(
                                        "部分（HTTP 通，WebSocket 失败：{}）",
                                        m.ws_error.as_deref().unwrap_or("未知")
                                    ),
                                    (true, None) => "是（TLS+HTTP 探活通过）".into(),
                                    (false, _) => "否（可能连不上）".into(),
                                },
                            ),
                            ("TCP 中位数", fmt_ms(m.tcp_median_ms)),
                            ("TCP p95", fmt_ms(m.tcp_p95_ms)),
                            ("抖动", fmt_ms(m.jitter_ms)),
                            (
                                "TLS",
                                m.tls_ms
                                    .map(|v| format!("{v:.0}ms"))
                                    .unwrap_or_else(|| error_short(m.error.as_deref()).into()),
                            ),
                            (
                                "下载",
                                m.download_mbps
                                    .map(|v| format!("{v:.1}MB/s"))
                                    .unwrap_or_else(|| "未测".into()),
                            ),
                            (
                                "评分",
                                m.score
                                    .map(|v| format!("{v:.0}"))
                                    .unwrap_or_else(|| "—".into()),
                            ),
                            (
                                "采样",
                                m.tcp_samples_ms
                                    .iter()
                                    .map(|v| format!("{v:.0}"))
                                    .collect::<Vec<_>>()
                                    .join(" / "),
                            ),
                        ];
                        for (k, v) in rows {
                            ui.horizontal(|ui| {
                                form_label(ui, 92.0, k);
                                ui.label(RichText::new(v).size(14.0).color(TEXT));
                            });
                        }
                        if let Some(e) = &m.error {
                            ui.label(
                                RichText::new(format!("失败原因：{e}"))
                                    .size(13.0)
                                    .color(WARN),
                            );
                        }
                    });
                if !open {
                    self.detail_entry = None;
                }
            } else {
                self.detail_entry = None;
            }
        }
        if let Some(i) = self.detail_exit {
            if let Some(m) = self.exit_rows.get(i).cloned() {
                let mut open = true;
                egui::Window::new(format!("出口详情 · {}", m.host))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.set_min_width(340.0);
                        let rows = [
                            ("ProxyIP", format!("{}:{}", m.host, m.port)),
                            (
                                "出口 IP",
                                m.exit_ip.clone().unwrap_or_else(|| "未知".into()),
                            ),
                            (
                                "国家",
                                m.country()
                                    .map(|c| c.to_string())
                                    .unwrap_or_else(|| "未知".into()),
                            ),
                            ("colo", m.colo.clone().unwrap_or_else(|| "UNK".into())),
                            ("TCP 中位数", fmt_ms(m.tcp_median_ms)),
                            ("TCP p95", fmt_ms(m.tcp_p95_ms)),
                            (
                                "评分",
                                m.score
                                    .map(|v| format!("{v:.0}"))
                                    .unwrap_or_else(|| "—".into()),
                            ),
                        ];
                        for (k, v) in rows {
                            ui.horizontal(|ui| {
                                form_label(ui, 92.0, k);
                                ui.label(RichText::new(v).size(14.0).color(TEXT));
                            });
                        }
                        ui.separator();
                        ui.label(RichText::new("目标矩阵").size(14.0).strong().color(TEXT));
                        for t in &m.targets {
                            ui.horizontal(|ui| {
                                form_label(ui, 150.0, &t.host);
                                ui.label(
                                    RichText::new(match t.median_ms {
                                        Some(v) => format!("{v:.0}ms"),
                                        None => error_short(t.error.as_deref()).into(),
                                    })
                                    .size(14.0)
                                    .color(TEXT),
                                );
                            });
                        }
                        if let Some(e) = &m.error {
                            ui.label(
                                RichText::new(format!("失败原因：{e}"))
                                    .size(13.0)
                                    .color(WARN),
                            );
                        }
                    });
                if !open {
                    self.detail_exit = None;
                }
            } else {
                self.detail_exit = None;
            }
        }
    }

    /// Commercial-style top menu bar (v0.6.1): every item calls the same
    /// logic as the page buttons; page bodies stay data-first.
    fn menu_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("menu_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(12, 4))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let busy = self.scan_state != ScanState::Idle;
                    ui.menu_button(RichText::new("扫描").size(14.5).color(TEXT), |ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new("开始入口扫描"))
                            .clicked()
                        {
                            self.page = Page::EntryScan;
                            self.start_entry_scan();
                            ui.close();
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("开始出口测评"))
                            .clicked()
                        {
                            self.page = Page::ExitTest;
                            self.start_exit_scan(false);
                            ui.close();
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("一键全自动优化"))
                            .clicked()
                        {
                            self.start_optimize();
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(busy, egui::Button::new("停止当前任务"))
                            .clicked()
                        {
                            self.cancel_job();
                            ui.close();
                        }
                    });
                    ui.menu_button(RichText::new("导出").size(14.5).color(TEXT), |ui| {
                        for format in [
                            ExportFormat::Edgetunnel,
                            ExportFormat::V2rayN,
                            ExportFormat::Clash,
                            ExportFormat::IpPort,
                        ] {
                            if ui.button(format!("复制{}配置", format.label())).clicked() {
                                self.settings.export_format = format;
                                self.save_settings();
                                match self.build_export_text() {
                                    Ok(text) => {
                                        let n = self.export_entries().len()
                                            + self.export_unverified_entries().len();
                                        let ctx2 = ui.ctx().clone();
                                        self.copy_with_toast(
                                            &ctx2,
                                            text,
                                            &format!("{n} 条{}配置", format.label()),
                                        );
                                        self.store.log_export_async(
                                            crate::runtime::utc_now_string(),
                                            format.key().to_string(),
                                            format!("{n} entries"),
                                        );
                                    }
                                    Err(e) => {
                                        self.status_note = e;
                                        self.page = Page::ConfigMonitor;
                                    }
                                }
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("打开导出设置").clicked() {
                            self.page = Page::ConfigMonitor;
                            ui.close();
                        }
                    });
                    ui.menu_button(RichText::new("监控").size(14.5).color(TEXT), |ui| {
                        let mut enabled = self.settings.monitor_enabled;
                        if ui.checkbox(&mut enabled, "定时复测").changed() {
                            self.settings.monitor_enabled = enabled;
                            self.save_settings();
                        }
                        ui.horizontal(|ui| {
                            ui.label("间隔（分钟）");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut self.settings.monitor_interval_min)
                                        .range(5..=720),
                                )
                                .changed()
                            {
                                self.save_settings();
                            }
                        });
                        if ui.button("立即复测").clicked() {
                            self.page = Page::ConfigMonitor;
                            self.start_monitor();
                            ui.close();
                        }
                        if ui.button("监控日志").clicked() {
                            self.page = Page::ConfigMonitor;
                            ui.close();
                        }
                    });
                    ui.menu_button(RichText::new("设置").size(14.5).color(TEXT), |ui| {
                        if ui.button("入口扫描参数（候选/并发/精测）").clicked() {
                            self.page = Page::EntryScan;
                            self.entry_config_open = true;
                            ui.close();
                        }
                        if ui.button("验证域名（自有 edgetunnel 域名）").clicked() {
                            self.page = Page::EntryScan;
                            ui.close();
                        }
                        if ui.button("ProxyIP 源与目标站").clicked() {
                            self.page = Page::ExitTest;
                            self.exit_config_open = true;
                            ui.close();
                        }
                        if ui.button("导出与监控设置").clicked() {
                            self.page = Page::ConfigMonitor;
                            ui.close();
                        }
                    });
                    ui.menu_button(RichText::new("帮助").size(14.5).color(TEXT), |ui| {
                        if ui.button("验收口径说明").clicked() {
                            self.show_criteria = true;
                            ui.close();
                        }
                        if ui.button("关于 RouteForgeRs").clicked() {
                            self.show_about = true;
                            ui.close();
                        }
                    });
                });
            });
    }

    fn help_windows(&mut self, ctx: &egui::Context) {
        if self.show_criteria {
            let mut open = true;
            egui::Window::new("验收口径")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(460.0);
                    for line in [
                        "· 验收双门槛：真连接延迟中位数 ≤130ms 且 p95 <300ms，两条同时满足才算达标；丢包/抖动/吞吐记录看稳定性。",
                        "· 已验证 = 对验证域名 TLS+HTTP 探活通过，并加测 WebSocket 握手（101 才算通，路径 /）。TCP/下载/trace 通都不代表 WS 可用，逐 IP 不同。",
                        "· 导出默认只含已验证且双达标的入口；本轮若有入口 WS 探活通过，WS 失败/未测的入口降入未验证组单独分组、默认不勾选。",
                        "· 组合估算=入口实测中位数+出口地区距离档位（非实测）；本地测的 ProxyIP 延迟不代表 Worker→ProxyIP 延迟、不计入组合，真端到端以节点实连为准。",
                    ] {
                        ui.label(RichText::new(line).size(14.0).color(TEXT));
                        ui.add_space(SP2);
                    }
                });
            self.show_criteria = open;
        }
        if self.show_about {
            let mut open = true;
            egui::Window::new("关于 RouteForgeRs")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(420.0);
                    ui.label(
                        RichText::new(format!(
                            "RouteForgeRs 线路优选器 v{}",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(16.0)
                        .strong()
                        .color(TEXT),
                    );
                    ui.add_space(SP2);
                    ui.label(
                        RichText::new(
                            "自动寻找 Cloudflare 入口 × 出口最优组合的诊断优化工具。只生成配置文本供复制确认，不内置节点、不自动改配置；全部数据存同目录 routeforgers.db。",
                        )
                        .size(14.0)
                        .color(TEXT_MUTED),
                    );
                });
            self.show_about = open;
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        // No exact_height: declaring one (92/94) while the frame adds
        // its own margins left an unpainted black band under the
        // panel (v0.6.5 field shot). Let the panel size to content.
        egui::TopBottomPanel::top("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT)),
            )
            .show(ctx, |ui| {
                let row_w = ui.available_width();
                // Row 1: brand / network / baseline / last scan, with the
                // data-file name pinned inside the right padding. The
                // right item gets an explicit remaining-width slot so it
                // can never spill past the panel edge (v0.6.5).
                ui.allocate_ui_with_layout(
                    egui::vec2(row_w, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new("RouteForgeRs")
                                .font(heading_font(21.0))
                                .color(ACCENT),
                        );
                        ui.add_space(SP2);
                        ui.separator();
                        ui.add_space(SP2);
                        ui.label(RichText::new("当前网络").size(13.5).color(TEXT_MUTED));
                        let resp = ui.add_sized(
                            [208.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.network_label)
                                .hint_text("如：家里宽带 / 办公网络")
                                .vertical_align(Align::Center),
                        );
                        if resp.lost_focus() {
                            self.save_settings();
                        }
                        ui.add_space(SP2);
                        ui.separator();
                        ui.add_space(SP2);
                        let baseline = self
                            .latest_run
                            .as_ref()
                            .and_then(|r| r.best_tcp_median_ms)
                            .map(|ms| format!("{ms:.0} ms"))
                            .unwrap_or_else(|| "暂无".to_string());
                        ui.label(RichText::new("基线延迟").size(13.5).color(TEXT_MUTED));
                        ui.label(RichText::new(baseline).size(15.0).strong().color(TEXT));
                        ui.add_space(SP2);
                        ui.separator();
                        ui.add_space(SP2);
                        let last = self
                            .latest_run
                            .as_ref()
                            .map(|r| r.started_at.clone())
                            .unwrap_or_else(|| "暂无".to_string());
                        ui.label(RichText::new("最近扫描").size(13.5).color(TEXT_MUTED));
                        ui.label(RichText::new(last).size(15.0).strong().color(TEXT));
                        // Right-aligned data-file name (full path on hover),
                        // hidden on narrow windows instead of clipping.
                        if row_w > 1080.0 {
                            let name = self
                                .store
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let text = format!("数据文件 {name}");
                            let text_w = 7.0 * text.chars().count() as f32 + 24.0;
                            let gap = (ui.available_width() - text_w).max(SP2);
                            ui.add_space(gap);
                            ui.label(RichText::new(text).size(FONT_SMALL).color(TEXT_FAINT))
                                .on_hover_text(self.store.path.display().to_string());
                        }
                    },
                );
                ui.add_space(SP2);
                // Row 2: global task progress, visible on every page.
                // Same progress_bar component as the segmented bars;
                // width adapts, cancel button owns a fixed right slot.
                ui.allocate_ui_with_layout(
                    egui::vec2(row_w, 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| match &self.task {
                        Some(task) => {
                            let phase = task.phases.get(task.current);
                            let phase_label = phase.map(|p| p.label.clone()).unwrap_or_default();
                            ui.label(
                                RichText::new(format!("{} · {}", task.kind.label(), phase_label))
                                    .size(13.5)
                                    .strong()
                                    .color(ACCENT),
                            );
                            ui.add_space(SP3);
                            let bar_w = (row_w * 0.30).clamp(180.0, 420.0);
                            progress_bar(ui, bar_w, task.overall, ACCENT2);
                            ui.add_space(SP3);
                            let counts = phase
                                .map(|p| {
                                    if p.total > 0 {
                                        format!("{}/{}", p.done, p.total)
                                    } else {
                                        "准备中".to_string()
                                    }
                                })
                                .unwrap_or_default();
                            ui.label(
                                RichText::new(format!(
                                    "{:.0}% · {} · {}",
                                    task.overall * 100.0,
                                    counts,
                                    task.eta_text()
                                ))
                                .size(13.0)
                                .color(TEXT_MUTED),
                            );
                            // Cancel: explicit remaining-width slot,
                            // button fully inside the panel padding.
                            let gap = (ui.available_width() - 88.0).max(SP2);
                            ui.add_space(gap);
                            if ui
                                .add_enabled(
                                    self.scan_state == ScanState::Running,
                                    egui::Button::new(RichText::new("取消任务").size(13.5))
                                        .corner_radius(egui::CornerRadius::same(8))
                                        .min_size(egui::vec2(88.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.cancel_job();
                            }
                        }
                        None => {
                            ui.label(
                                RichText::new(if self.last_task_note.is_empty() {
                                    "空闲 · 暂无运行任务".to_string()
                                } else {
                                    format!("空闲 · 最近完成：{}", self.last_task_note)
                                })
                                .size(13.0)
                                .color(TEXT_FAINT),
                            );
                        }
                    },
                );
            });
    }

    fn side_nav(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .exact_width(220.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(12, 16))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT)),
            )
            .show(ctx, |ui| {
                for page in [
                    Page::Dashboard,
                    Page::EntryScan,
                    Page::ExitTest,
                    Page::Combine,
                    Page::ConfigMonitor,
                ] {
                    if self.nav_item(ui, page) {
                        self.page = page;
                    }
                    ui.add_space(SP2);
                }
                ui.add_space(SP3);
                ui.separator();
                ui.add_space(SP3);
                ui.label(
                    RichText::new(format!(
                        "RouteForgeRs v{}\n功能按阶段逐步接通",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .size(FONT_SMALL)
                    .color(TEXT_FAINT),
                );
            });
    }

    /// Custom-drawn nav item: title and stage hint left-aligned in one
    /// column, fixed height, clear selected/hover states.
    fn nav_item(&self, ui: &mut egui::Ui, page: Page) -> bool {
        let selected = self.page == page;
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), NAV_ITEM_H),
            egui::Sense::click(),
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let painter = ui.painter();
        let fill = if selected {
            BG_SELECTED
        } else if resp.hovered() {
            BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, 10.0, fill);
        if selected {
            let bar = egui::Rect::from_min_size(
                rect.min + egui::vec2(0.0, 10.0),
                egui::vec2(4.0, NAV_ITEM_H - 20.0),
            );
            painter.rect_filled(bar, 2.0, ACCENT);
        }
        let text_x = rect.left() + SP4;
        let title_font = if selected {
            heading_font(17.0)
        } else {
            egui::FontId::proportional(16.5)
        };
        painter.text(
            egui::pos2(text_x, rect.top() + 10.0),
            egui::Align2::LEFT_TOP,
            page.title(),
            title_font,
            if selected { Color32::WHITE } else { TEXT },
        );
        painter.text(
            egui::pos2(text_x, rect.top() + 36.0),
            egui::Align2::LEFT_TOP,
            page.stage_hint(),
            egui::FontId::proportional(11.5),
            if selected {
                Color32::from_rgb(0xC9, 0xC2, 0xFF)
            } else {
                TEXT_FAINT
            },
        );
        resp.clicked()
    }

    fn page_dashboard(&mut self, ui: &mut egui::Ui) {
        if self.showing_sample && self.combinations.is_empty() {
            sample_banner(
                ui,
                "尚无实测数据：先跑入口扫描与出口测评，或点一键全自动优化。",
            );
        }
        // Best entry: prefer this session's summary, else restored DB rows.
        let best_card: Option<(String, String)> = if self.showing_sample {
            None
        } else {
            let median = self
                .entry_rows
                .iter()
                .find(|m| m.verified() && m.acceptance_pass())
                .and_then(|m| m.tcp_median_ms)
                .or_else(|| self.last_summary.as_ref().and_then(|s| s.best_median_ms))
                .or_else(|| self.latest_run.as_ref().and_then(|r| r.best_tcp_median_ms));
            let best_row = self
                .entry_rows
                .iter()
                .find(|m| m.verified() && m.acceptance_pass())
                .or_else(|| self.entry_rows.iter().find(|m| m.verified()))
                .or_else(|| self.entry_rows.first());
            match (median, best_row) {
                (Some(ms), Some(best)) => Some((
                    format!("{ms:.0} ms"),
                    format!(
                        "{} · 落地 {} · p95 {} · {}",
                        best.ip,
                        match (&best.colo, colo_note(best)) {
                            (Some(c), _) if !c.is_empty() && c != "UNK" => c.clone(),
                            (_, Some(note)) => format!("未知（{note}）"),
                            _ => "未知".to_string(),
                        },
                        best.tcp_p95_ms
                            .map(|v| format!("{v:.0}ms"))
                            .unwrap_or_else(|| "暂无".to_string()),
                        if best.acceptance_pass() {
                            "双达标（中位数≤130 且 p95<300）"
                        } else {
                            "未达标（须中位数≤130 且 p95<300）"
                        }
                    ),
                )),
                _ => None,
            }
        };
        let best_exit = self.exit_rows.iter().find(|m| m.tcp_median_ms.is_some());
        let best_combo = self.combinations.first();
        // End-to-end measurement outranks the estimate (v0.7.0).
        let best_e2e = self.best_e2e().cloned();
        let best_baseline = self.best_e2e_baseline().cloned();
        let best_proxy = self.best_e2e_proxyip().cloned();
        ui.columns(4, |cols| {
            match &best_card {
                Some((value, sub)) => {
                    stat_card(&mut cols[0], "最优入口（实测）", value, sub, ACCENT)
                }
                None => stat_card(&mut cols[0], "最优入口", "— —", "入口扫描后显示", ACCENT),
            }
            match best_exit {
                Some(m) => stat_card(
                    &mut cols[1],
                    "最优出口（地区/可达）",
                    m.country().unwrap_or("未知"),
                    &format!(
                        "{} · 评分 {}",
                        m.host,
                        m.score
                            .map(|v| format!("{v:.0}"))
                            .unwrap_or_else(|| "暂无".into())
                    ),
                    ACCENT2,
                ),
                None => stat_card(&mut cols[1], "最优出口", "— —", "出口测评后显示", ACCENT2),
            }
            match &best_e2e {
                Some(m) => stat_card(
                    &mut cols[2],
                    "端到端最优（稳态实测）",
                    &format!("{:.0} ms", m.rank_ms().unwrap_or(0.0)),
                    &format!(
                        "{}（{}）→ {} · p95 {}",
                        m.entry_ip,
                        m.colo.as_deref().unwrap_or("UNK"),
                        m.exit_label(),
                        m.p95_ms
                            .map(|v| format!("{v:.0}ms"))
                            .unwrap_or_else(|| "暂无".to_string())
                    ),
                    ACCENT,
                ),
                None => match best_combo {
                    Some(c) => stat_card(
                        &mut cols[2],
                        "组合估算（入口+地区距离）",
                        &format!("{:.0} ms", c.est_total_ms),
                        &format!(
                            "{} → {}（地区距离估算，非实测）",
                            c.colo.as_deref().unwrap_or("入口"),
                            c.exit_country.as_deref().unwrap_or("出口")
                        ),
                        ACCENT,
                    ),
                    None => stat_card(
                        &mut cols[2],
                        "组合估算（入口+地区距离）",
                        "暂无",
                        "组合计算后显示",
                        ACCENT,
                    ),
                },
            }
            match (&best_baseline, &best_proxy) {
                (Some(b), Some(px)) => {
                    let (bm, pm) = (b.rank_ms().unwrap_or(0.0), px.rank_ms().unwrap_or(0.0));
                    stat_card(
                        &mut cols[3],
                        "直连基线 vs ProxyIP（实测）",
                        if bm <= pm {
                            "直连不慢"
                        } else {
                            "ProxyIP 更快"
                        },
                        &format!("基线 {bm:.0}ms · ProxyIP 最优 {pm:.0}ms"),
                        ACCENT2,
                    )
                }
                (Some(b), None) => stat_card(
                    &mut cols[3],
                    "直连基线（实测）",
                    &format!("{:.0} ms", b.rank_ms().unwrap_or(0.0)),
                    "本轮无可用 ProxyIP 组合对比",
                    ACCENT2,
                ),
                _ => match best_combo {
                    Some(c) => stat_card(
                        &mut cols[3],
                        "综合评分",
                        &format!("{:.0}", c.score),
                        "入口 × 出口加权",
                        ACCENT2,
                    ),
                    None => stat_card(&mut cols[3], "综合评分", "暂无", "入口 × 出口加权", ACCENT2),
                },
            }
        });
        ui.add_space(SP3);
        let idle = self.scan_state == ScanState::Idle;
        if primary_button(
            ui,
            if idle {
                "一键全自动优化"
            } else {
                "优化运行中…"
            },
            idle,
        )
        .clicked()
        {
            self.start_optimize();
        }
        ui.add_space(SP3);
        section_title(ui, "任务状态");
        ui.add_space(SP3);
        panel(ui, |ui| {
            match &self.task {
                Some(task) => {
                    ui.label(
                        RichText::new(format!(
                            "正在运行：{} · {:.0}% · {}",
                            task.kind.label(),
                            task.overall * 100.0,
                            task.eta_text()
                        ))
                        .size(FONT_BODY)
                        .strong()
                        .color(ACCENT),
                    );
                    ui.add_space(SP3);
                    segmented_progress(ui, &task.phases, task.current);
                }
                None => {
                    ui.label(
                        RichText::new("当前无运行任务")
                            .size(FONT_BODY)
                            .color(TEXT_MUTED),
                    );
                }
            }
            ui.add_space(SP3);
            let entry_note = match &self.last_summary {
                Some(s) => format!(
                    "入口扫描 {} · 可用 {}/{} · 最优中位数 {}",
                    s.started_at,
                    s.ok,
                    s.total,
                    s.best_median_ms
                        .map(|v| format!("{v:.0}ms"))
                        .unwrap_or_else(|| "暂无".into())
                ),
                None => "入口扫描：暂无完成记录".to_string(),
            };
            let exit_note = match &self.last_exit_summary {
                Some(s) => format!(
                    "出口测评 {} · 可用 {}/{} · 最优 {}（{}）",
                    s.started_at,
                    s.ok,
                    s.total,
                    s.best_host.as_deref().unwrap_or("暂无"),
                    s.best_country.as_deref().unwrap_or("未知")
                ),
                None => "出口测评：暂无完成记录".to_string(),
            };
            ui.label(RichText::new(entry_note).size(13.5).color(TEXT_MUTED));
            ui.add_space(SP1);
            ui.label(RichText::new(exit_note).size(13.5).color(TEXT_MUTED));
            let e2e_note = match &self.last_e2e_summary {
                Some(s) => format!(
                    "端到端实测 {} · 可用 {}/{} · 最优 {}（{}）",
                    s.started_at,
                    s.ok,
                    s.total,
                    s.best_median_ms
                        .map(|v| format!("{v:.0}ms"))
                        .unwrap_or_else(|| "暂无".into()),
                    s.best_label.as_deref().unwrap_or("暂无")
                ),
                None if !self.e2e_rows.is_empty() => {
                    format!("端到端实测：{}", self.e2e_meta)
                }
                None => "端到端实测：暂无完成记录（组合页启动）".to_string(),
            };
            ui.add_space(SP1);
            ui.label(RichText::new(e2e_note).size(13.5).color(TEXT_MUTED));
        });
        ui.add_space(SP3);
        ui.horizontal(|ui| {
            section_title(ui, "延迟趋势");
            ui.add_space(SP4);
            if ui
                .selectable_label(!self.trend_combine, "入口中位数")
                .clicked()
            {
                self.trend_combine = false;
            }
            if ui
                .selectable_label(self.trend_combine, "组合估算")
                .clicked()
            {
                self.trend_combine = true;
            }
        });
        ui.add_space(SP3);
        let series: &Vec<(String, f64)> = if self.trend_combine {
            &self.history_combine
        } else {
            &self.history_entry
        };
        if series.is_empty() {
            sample_banner(
                ui,
                "暂无历史记录：完成入口扫描/组合计算后，这里绘制 SQLite 真实趋势。",
            );
        }
        panel(ui, |ui| {
            let width = ui.available_width();
            let (rect, _resp) =
                ui.allocate_exact_size(egui::vec2(width, 252.0), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            // Plot area with real padding (v0.6.5): title row on top,
            // date labels at the bottom, points never touch an edge.
            let plot = egui::Rect::from_min_max(
                rect.left_top() + egui::vec2(16.0, 36.0),
                rect.right_bottom() + egui::vec2(-16.0, -30.0),
            );
            for i in 0..=4 {
                let y = plot.top() + plot.height() * i as f32 / 4.0;
                painter.line_segment(
                    [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
                    egui::Stroke::new(1.0_f32, BORDER_SOFT),
                );
            }
            if series.len() >= 2 {
                let values: Vec<f64> = series.iter().map(|(_, v)| *v).collect();
                let min = values.iter().cloned().fold(f64::MAX, f64::min);
                let max = values.iter().cloned().fold(f64::MIN, f64::max);
                // Y range padded 18% both ends so extremes keep clear
                // of the plot edges instead of sitting on them.
                let raw_span = (max - min).max(10.0);
                let pad_min = min - raw_span * 0.18;
                let span = raw_span * 1.36;
                let pts_raw: Vec<(f32, f32)> = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        (
                            i as f32 / (values.len() - 1) as f32,
                            1.0 - ((v - pad_min) / span) as f32,
                        )
                    })
                    .collect();
                let pts: Vec<egui::Pos2> = decimate(&pts_raw, 120)
                    .iter()
                    .map(|(x, y)| {
                        egui::pos2(
                            plot.left() + x * plot.width(),
                            plot.top() + y * plot.height(),
                        )
                    })
                    .collect();
                for w in pts.windows(2) {
                    painter.line_segment([w[0], w[1]], egui::Stroke::new(2.5_f32, ACCENT));
                }
                for p in &pts {
                    painter.circle_filled(*p, 4.0, ACCENT);
                    painter.circle_filled(*p, 1.8, Color32::WHITE);
                }
                let latest = values.last().copied().unwrap_or(0.0);
                painter.text(
                    rect.left_top() + egui::vec2(SP3, SP2),
                    egui::Align2::LEFT_TOP,
                    format!(
                        "{} · {} 个记录点 · 最新 {:.0}ms · 最低 {:.0}ms · 最高 {:.0}ms",
                        if self.trend_combine {
                            "组合估算（入口+地区距离）"
                        } else {
                            "入口最优中位数"
                        },
                        values.len(),
                        latest,
                        min,
                        max
                    ),
                    egui::FontId::proportional(13.5),
                    TEXT_MUTED,
                );
                if let (Some(first), Some(last)) = (series.first(), series.last()) {
                    painter.text(
                        rect.left_bottom() + egui::vec2(SP3, -SP2),
                        egui::Align2::LEFT_BOTTOM,
                        &first.0,
                        egui::FontId::proportional(11.5),
                        TEXT_FAINT,
                    );
                    painter.text(
                        rect.right_bottom() + egui::vec2(-SP3, -SP2),
                        egui::Align2::RIGHT_BOTTOM,
                        &last.0,
                        egui::FontId::proportional(11.5),
                        TEXT_FAINT,
                    );
                }
            } else {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    if series.len() == 1 {
                        "只有 1 个历史记录点，再跑一轮即可成趋势"
                    } else {
                        "暂无历史数据"
                    },
                    egui::FontId::proportional(14.0),
                    TEXT_FAINT,
                );
            }
        });
    }

    fn page_entry(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        // Compact toolbar: actions + one-line parameter summary; the full
        // parameter form is collapsible and closed by default (v0.6.1),
        // so the ranking table owns the page.
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                let idle = self.scan_state == ScanState::Idle;
                if primary_button(ui, if idle { "开始扫描" } else { "扫描中…" }, idle).clicked()
                {
                    self.start_entry_scan();
                }
                if secondary_button(ui, "停止", self.scan_state == ScanState::Running).clicked() {
                    self.cancel_job();
                }
                ui.add_space(SP2);
                form_label(ui, 68.0, "验证域名");
                let r = ui.add_sized(
                    [196.0, CTRL_H],
                    egui::TextEdit::singleline(&mut self.settings.test_host)
                        .hint_text("可填自己的 edgetunnel 域名")
                        .background_color(BG_INPUT)
                        .text_color(TEXT)
                        .vertical_align(Align::Center),
                );
                if r.lost_focus() {
                    changed = true;
                }
                if ui.available_width() > 430.0 {
                    ui.label(
                        RichText::new(format!(
                            "候选 {} · 并发 {} · 精测 {} · Top {}",
                            self.settings.candidate_count,
                            self.settings.concurrency,
                            self.settings.fine_count,
                            self.settings.top_n
                        ))
                        .size(13.5)
                        .color(TEXT_MUTED),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if config_toggle(ui, self.entry_config_open).clicked() {
                        self.entry_config_open = !self.entry_config_open;
                    }
                });
            });
            if self.entry_config_open {
                ui.add_space(SP3);
                ui.separator();
                ui.add_space(SP2);
                // Two compact rows, three label+control pairs each.
                let label_w = 68.0;
                let ctrl_w = 104.0;
                for row in 0..2 {
                    ui.horizontal(|ui| {
                        let labels: [&str; 3] = if row == 0 {
                            ["候选数量", "并发", "端口"]
                        } else {
                            ["精测数量", "显示 Top N", "测试域名"]
                        };
                        for (col, label) in labels.iter().enumerate() {
                            if col > 0 {
                                ui.add_space(SP4);
                            }
                            form_label(ui, label_w, label);
                            changed |= match (row, col) {
                                (0, 0) => ui
                                    .add_sized(
                                        [ctrl_w, CTRL_H],
                                        egui::DragValue::new(&mut self.settings.candidate_count)
                                            .range(100..=20000)
                                            .speed(50),
                                    )
                                    .changed(),
                                (0, 1) => ui
                                    .add_sized(
                                        [ctrl_w, CTRL_H],
                                        egui::DragValue::new(&mut self.settings.concurrency)
                                            .range(10..=1000)
                                            .speed(5),
                                    )
                                    .changed(),
                                (0, _) => ui
                                    .add_sized(
                                        [ctrl_w, CTRL_H],
                                        egui::DragValue::new(&mut self.settings.port)
                                            .range(1..=65535),
                                    )
                                    .changed(),
                                (1, 0) => ui
                                    .add_sized(
                                        [ctrl_w, CTRL_H],
                                        egui::DragValue::new(&mut self.settings.fine_count)
                                            .range(10..=500)
                                            .speed(5),
                                    )
                                    .changed(),
                                (1, 1) => ui
                                    .add_sized(
                                        [ctrl_w, CTRL_H],
                                        egui::DragValue::new(&mut self.settings.top_n)
                                            .range(5..=100),
                                    )
                                    .changed(),
                                _ => ui
                                    .add_sized(
                                        [ctrl_w + 76.0, CTRL_H],
                                        egui::TextEdit::singleline(&mut self.settings.test_host)
                                            .vertical_align(Align::Center),
                                    )
                                    .lost_focus(),
                            };
                        }
                    });
                    ui.add_space(SP2);
                }
                ui.label(
                    RichText::new("参数自动保存到 SQLite · 两阶段扫描：TCP 粗筛 → TLS/下载精测")
                        .size(FONT_SMALL)
                        .color(TEXT_FAINT),
                );
            }
            ui.add_space(SP2);
            match &self.task {
                Some(task) if task.kind == TaskKind::Entry || task.kind == TaskKind::Optimize => {
                    segmented_progress(ui, &task.phases, task.current);
                }
                _ => segmented_progress(
                    ui,
                    &[
                        PhaseState {
                            label: "入口粗筛".into(),
                            done: 0,
                            total: 0,
                        },
                        PhaseState {
                            label: "入口精测".into(),
                            done: 0,
                            total: 0,
                        },
                    ],
                    0,
                ),
            }
        });
        if changed {
            self.save_settings();
            self.status_note = "参数已保存到 SQLite".to_string();
        }
        ui.add_space(SP3);
        if !self.showing_sample && !self.entry_rows.is_empty() {
            let funnel = entry_funnel(&self.entry_rows);
            ui.label(
                RichText::new(funnel.line())
                    .size(13.5)
                    .strong()
                    .color(ACCENT),
            );
            ui.add_space(SP2);
            if let Some(diag) = funnel.reset_diagnosis(&self.settings.test_host) {
                warn_banner(ui, &diag);
            }
        }
        ui.horizontal(|ui| {
            section_title(ui, "入口排名");
            ui.add_space(SP3);
            let meta = if self.showing_sample {
                "示例数据（2000 行虚拟化演示），点开始扫描替换为实测".to_string()
            } else if !self.scan_meta.is_empty() {
                self.scan_meta.clone()
            } else {
                String::new()
            };
            ui.label(RichText::new(meta).size(FONT_SMALL).color(TEXT_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("左键选中 · 右键菜单")
                        .size(FONT_SMALL)
                        .color(TEXT_FAINT),
                );
            });
        });
        ui.add_space(SP2);
        self.entry_table(ui);
    }

    fn entry_table(&mut self, ui: &mut egui::Ui) {
        let spec: [(&str, f32, Align); 9] = [
            ("排名", 56.0, Align::Center),
            ("入口 IP", 156.0, Align::Min),
            ("端口", 64.0, Align::Center),
            ("TCP 中位", 124.0, Align::Max),
            ("TCP p95", 124.0, Align::Max),
            ("TLS", 112.0, Align::Max),
            ("下载", 104.0, Align::Max),
            ("落地", 108.0, Align::Center),
            ("评分", 92.0, Align::Center),
        ];
        let base_total: f32 = spec.iter().map(|c| c.1).sum();
        let scale = (ui.available_width() / base_total).clamp(0.72, 1.12);
        let widths: Vec<f32> = spec.iter().map(|c| c.1 * scale).collect();
        // Header band; clicking it clears the selection.
        let header = egui::Frame::new()
            .fill(Color32::from_rgb(0x1A, 0x20, 0x52))
            .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(egui::CornerRadius::same(RADIUS_CTRL))
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for ((h, _, align), w) in spec.iter().zip(widths.iter()) {
                        cell(ui, *w, *align, h, ACCENT, 14.0, true);
                    }
                });
            })
            .response;
        if header.interact(egui::Sense::click()).clicked() {
            self.selected_entry = None;
        }
        ui.add_space(SP1);
        let display_rows: Vec<[String; 9]> = if self.showing_sample {
            self.sample_rows.clone()
        } else {
            let limit = if self.scan_state == ScanState::Idle {
                self.settings.top_n.max(1)
            } else {
                100
            };
            self.entry_rows
                .iter()
                .take(limit)
                .enumerate()
                .map(|(i, m)| entry_row_strings(i + 1, m))
                .collect()
        };
        if display_rows.is_empty() && !self.showing_sample {
            ui.label(
                RichText::new("暂无可用入口（扫描中或全部超时）")
                    .size(FONT_BODY)
                    .color(TEXT_MUTED),
            );
            return;
        }
        // Table fills all remaining page height (v0.6.1 data-first layout).
        let table_h = ui.available_height().max(160.0);
        enum Act {
            Copy(String, &'static str),
            Export(String),
            Detail(usize),
        }
        let mut action: Option<Act> = None;
        let mut clicked_row: Option<usize> = None;
        let selected = self.selected_entry;
        let sample = self.showing_sample;
        egui::ScrollArea::vertical()
            .id_salt("entry_table")
            .max_height(table_h)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H + 4.0, display_rows.len(), |ui, range| {
                for i in range {
                    let row = &display_rows[i];
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ROW_H + 4.0),
                        egui::Sense::click(),
                    );
                    let fill = if selected == Some(i) {
                        ROW_SELECTED
                    } else if resp.hovered() {
                        BG_HOVER
                    } else if i % 2 == 1 {
                        ROW_ALT
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, 6.0, fill);
                    if selected == Some(i) {
                        ui.painter().rect_stroke(
                            rect,
                            6.0,
                            egui::Stroke::new(1.0_f32, ACCENT),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let inner = rect.shrink2(egui::vec2(8.0, 2.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            for (ci, ((_, _, align), (text, w))) in
                                spec.iter().zip(row.iter().zip(widths.iter())).enumerate()
                            {
                                let color = if ci >= 5
                                    && matches!(
                                        text.as_str(),
                                        "超时"
                                            | "重置"
                                            | "证书"
                                            | "拒绝"
                                            | "不可达"
                                            | "HTTP"
                                            | "失败"
                                    )
                                    || text.starts_with("UNK")
                                    || text.contains("未达标")
                                {
                                    WARN
                                } else if ci == 7 {
                                    ACCENT2
                                } else {
                                    TEXT
                                };
                                cell(ui, *w, *align, text, color, FONT_TABLE, false);
                            }
                        });
                    });
                    if resp.clicked() {
                        clicked_row = Some(i);
                    }
                    if resp.secondary_clicked() {
                        clicked_row = Some(i);
                    }
                    let ip = row[1].clone();
                    let port: u16 = row[2].parse().unwrap_or(443);
                    let colo = if row[7] == "—" {
                        None
                    } else {
                        Some(row[7].clone())
                    };
                    resp.context_menu(|ui| {
                        ui.set_min_width(220.0);
                        ui.label(
                            RichText::new(format!("入口 {ip}:{port}"))
                                .size(13.5)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.separator();
                        let (c_ip, c_ipport, c_edge) = entry_copy_texts(&ip, port, colo.as_deref());
                        if ui.button("复制 IP").clicked() {
                            action = Some(Act::Copy(c_ip, "入口 IP"));
                            ui.close();
                        }
                        if ui.button("复制 IP:端口").clicked() {
                            action = Some(Act::Copy(c_ipport, "IP:端口"));
                            ui.close();
                        }
                        if ui.button("复制 edgetunnel 行").clicked() {
                            action = Some(Act::Copy(c_edge, "edgetunnel 行"));
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(!sample, egui::Button::new("用此入口导出"))
                            .clicked()
                        {
                            action = Some(Act::Export(ip.clone()));
                            ui.close();
                        }
                        if ui
                            .add_enabled(!sample, egui::Button::new("查看详情"))
                            .clicked()
                        {
                            action = Some(Act::Detail(i));
                            ui.close();
                        }
                        if sample {
                            ui.label(
                                RichText::new("示例行：实测后可导出/看详情")
                                    .size(FONT_SMALL)
                                    .color(TEXT_FAINT),
                            );
                        }
                    });
                }
            });
        if let Some(i) = clicked_row {
            // Right-click also selects; left-click toggles. A context-menu
            // action on the same frame keeps the row selected.
            if action.is_some() || self.selected_entry != Some(i) {
                self.selected_entry = Some(i);
            } else {
                self.selected_entry = toggle_selection(self.selected_entry, i);
            }
        }
        match action {
            Some(Act::Copy(text, what)) => {
                let ctx = ui.ctx().clone();
                self.copy_with_toast(&ctx, text, what);
            }
            Some(Act::Export(ip)) => {
                self.export_only_ip = Some(ip.clone());
                self.page = Page::ConfigMonitor;
                self.status_note = format!("导出已预选入口 {ip}，在配置页复制即可");
            }
            Some(Act::Detail(i)) => self.detail_entry = Some(i),
            None => {}
        }
    }

    fn page_exit(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        // Compact toolbar + collapsible source/target config (v0.6.1).
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                let idle = self.scan_state == ScanState::Idle;
                if primary_button(
                    ui,
                    if idle {
                        "开始出口测评"
                    } else {
                        "测评中…"
                    },
                    idle,
                )
                .clicked()
                {
                    self.start_exit_scan(false);
                }
                if secondary_button(ui, "停止", self.scan_state == ScanState::Running).clicked() {
                    self.cancel_job();
                }
                ui.add_space(SP2);
                let source_lines = self
                    .settings
                    .exit_sources
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count();
                if ui.available_width() > 540.0 {
                    ui.label(
                        RichText::new(format!(
                            "源 {} 条 · 目标 {} · 精测 {} · 并发 {}",
                            source_lines,
                            self.settings.exit_targets,
                            self.settings.exit_fine_count,
                            self.settings.exit_concurrency
                        ))
                        .size(13.5)
                        .color(TEXT_MUTED),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if config_toggle(ui, self.exit_config_open).clicked() {
                        self.exit_config_open = !self.exit_config_open;
                    }
                });
            });
            if self.exit_config_open {
                ui.add_space(SP3);
                ui.separator();
                ui.add_space(SP2);
                ui.label(
                    RichText::new(
                        "ProxyIP 按 SNI 转发；默认源为社区公开域名（未在本机验证可达，首跑即验证）· SG/JP/KR 优先，HK 不建议用于 AI 登录类目标",
                    )
                    .size(FONT_SMALL)
                    .color(TEXT_MUTED),
                );
                ui.add_space(SP2);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("ProxyIP 源（每行 host:port#国家）")
                                .size(FONT_SMALL)
                                .color(TEXT_MUTED),
                        );
                        let r = ui.add_sized(
                            [400.0, 76.0],
                            egui::TextEdit::multiline(&mut self.settings.exit_sources)
                                .font(egui::FontId::monospace(13.0)),
                        );
                        changed |= r.lost_focus();
                    });
                    ui.add_space(SP3);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("远程源 URL（可选，每行一个 https）")
                                .size(FONT_SMALL)
                                .color(TEXT_MUTED),
                        );
                        let r = ui.add_sized(
                            [340.0, 44.0],
                            egui::TextEdit::multiline(&mut self.settings.exit_source_urls)
                                .hint_text("https://example.com/proxyip.txt")
                                .font(egui::FontId::monospace(13.0)),
                        );
                        changed |= r.lost_focus();
                    });
                });
                ui.add_space(SP2);
                ui.horizontal(|ui| {
                    form_label(ui, 68.0, "目标站");
                    let r = ui.add_sized(
                        [360.0, CTRL_H],
                        egui::TextEdit::singleline(&mut self.settings.exit_targets)
                            .vertical_align(Align::Center),
                    );
                    changed |= r.lost_focus();
                    ui.add_space(SP3);
                    form_label(ui, 68.0, "精测数量");
                    changed |= ui
                        .add_sized(
                            [96.0, CTRL_H],
                            egui::DragValue::new(&mut self.settings.exit_fine_count).range(1..=100),
                        )
                        .changed();
                    ui.add_space(SP3);
                    form_label(ui, 48.0, "并发");
                    changed |= ui
                        .add_sized(
                            [96.0, CTRL_H],
                            egui::DragValue::new(&mut self.settings.exit_concurrency)
                                .range(5..=200),
                        )
                        .changed();
                });
            }
            ui.add_space(SP2);
            match &self.task {
                Some(task) if task.kind == TaskKind::Exit || task.kind == TaskKind::Optimize => {
                    segmented_progress(ui, &task.phases, task.current);
                }
                _ => segmented_progress(
                    ui,
                    &[
                        PhaseState {
                            label: "出口粗筛".into(),
                            done: 0,
                            total: 0,
                        },
                        PhaseState {
                            label: "出口精测".into(),
                            done: 0,
                            total: 0,
                        },
                    ],
                    0,
                ),
            }
        });
        if changed {
            self.save_settings();
            self.status_note = "出口设置已保存到 SQLite".to_string();
        }
        ui.add_space(SP3);
        ui.horizontal(|ui| {
            section_title(ui, "出口排名");
            ui.add_space(SP3);
            let meta = if self.exit_showing_sample {
                "尚无测评结果，点开始出口测评后显示真实排名".to_string()
            } else {
                self.exit_meta.clone()
            };
            ui.label(RichText::new(meta).size(FONT_SMALL).color(TEXT_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("左键选中 · 右键菜单")
                        .size(FONT_SMALL)
                        .color(TEXT_FAINT),
                );
            });
        });
        ui.label(
            RichText::new(
                "口径：本地测评只验证 ProxyIP 可达、目标站可达性与出口国家回显；本地延迟测的是你→ProxyIP，不代表 Worker→ProxyIP 延迟，不计入组合排序与估算。真端到端以节点实连为准。评分只看可达/成功率/地区（SG/JP/KR 优先、HK 慎用、CN 重罚）",
            )
            .size(FONT_SMALL)
            .color(TEXT_FAINT),
        );
        ui.add_space(SP2);
        self.exit_table(ui);
    }

    fn exit_table(&mut self, ui: &mut egui::Ui) {
        let targets = parse_targets(&self.settings.exit_targets);
        let shown_targets: Vec<String> = targets.iter().take(4).cloned().collect();
        let mut spec: Vec<(String, f32, Align)> = vec![
            ("出口".into(), 210.0, Align::Min),
            ("国家".into(), 56.0, Align::Center),
            ("出口 IP".into(), 128.0, Align::Min),
            ("TCP".into(), 84.0, Align::Max),
        ];
        for t in &shown_targets {
            spec.push((t.clone(), 118.0, Align::Max));
        }
        spec.push(("评分".into(), 64.0, Align::Center));
        spec.push(("状态".into(), 92.0, Align::Center));
        let base_total: f32 = spec.iter().map(|c| c.1).sum();
        let scale = (ui.available_width() / base_total).clamp(0.66, 1.1);
        let widths: Vec<f32> = spec.iter().map(|c| c.1 * scale).collect();
        let header = egui::Frame::new()
            .fill(Color32::from_rgb(0x1A, 0x20, 0x52))
            .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(egui::CornerRadius::same(RADIUS_CTRL))
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for ((h, _, align), w) in spec.iter().zip(widths.iter()) {
                        cell(ui, *w, *align, h, ACCENT, 13.5, true);
                    }
                });
            })
            .response;
        if header.interact(egui::Sense::click()).clicked() {
            self.selected_exit = None;
        }
        ui.add_space(SP1);
        if self.exit_rows.is_empty() {
            ui.label(RichText::new("暂无数据").size(FONT_BODY).color(TEXT_MUTED));
            return;
        }
        let rows: Vec<Vec<String>> = self
            .exit_rows
            .iter()
            .map(|m| {
                let mut row = vec![
                    format!("{}:{}", m.host, m.port),
                    m.country().unwrap_or("—").to_string(),
                    m.exit_ip.clone().unwrap_or_else(|| "—".into()),
                    fmt_ms(m.tcp_median_ms),
                ];
                for t in &shown_targets {
                    let v = m
                        .targets
                        .iter()
                        .find(|x| &x.host == t)
                        .and_then(|x| x.median_ms);
                    row.push(fmt_ms(v));
                }
                row.push(
                    m.score
                        .map(|v| format!("{v:.0}"))
                        .unwrap_or_else(|| "—".into()),
                );
                row.push(if m.tcp_median_ms.is_none() {
                    m.error.clone().unwrap_or_else(|| "失败".into())
                } else if m.country() == Some("HK") {
                    "HK 慎用".into()
                } else if m.fine_done {
                    "已精测".into()
                } else {
                    "粗筛".into()
                });
                row
            })
            .collect();
        let hosts: Vec<(String, u16)> = self
            .exit_rows
            .iter()
            .map(|m| (m.host.clone(), m.port))
            .collect();
        let table_h = ui.available_height().max(160.0);
        enum Act {
            Copy(String, &'static str),
            Detail(usize),
        }
        let mut action: Option<Act> = None;
        let mut clicked_row: Option<usize> = None;
        let mut right_clicked_row: Option<usize> = None;
        let selected = self.selected_exit;
        egui::ScrollArea::vertical()
            .id_salt("exit_table")
            .max_height(table_h)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H + 4.0, rows.len(), |ui, range| {
                for i in range {
                    let row = &rows[i];
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ROW_H + 4.0),
                        egui::Sense::click(),
                    );
                    let fill = if selected == Some(i) {
                        ROW_SELECTED
                    } else if resp.hovered() {
                        BG_HOVER
                    } else if i % 2 == 1 {
                        ROW_ALT
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, 6.0, fill);
                    if selected == Some(i) {
                        ui.painter().rect_stroke(
                            rect,
                            6.0,
                            egui::Stroke::new(1.0_f32, ACCENT),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let inner = rect.shrink2(egui::vec2(8.0, 2.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            for (ci, ((_, _, align), (text, w))) in
                                spec.iter().zip(row.iter().zip(widths.iter())).enumerate()
                            {
                                let color = if ci == 1 {
                                    ACCENT2
                                } else if ci == spec.len() - 1 && text == "HK 慎用" {
                                    WARN
                                } else {
                                    TEXT
                                };
                                cell(ui, *w, *align, text, color, 13.5, false);
                            }
                        });
                    });
                    if resp.clicked() {
                        clicked_row = Some(i);
                    }
                    if resp.secondary_clicked() {
                        right_clicked_row = Some(i);
                    }
                    let (host, port) = hosts[i].clone();
                    resp.context_menu(|ui| {
                        ui.set_min_width(220.0);
                        ui.label(
                            RichText::new(format!("出口 {host}:{port}"))
                                .size(13.5)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.separator();
                        if ui.button("复制 ProxyIP").clicked() {
                            action = Some(Act::Copy(host.clone(), "ProxyIP"));
                            ui.close();
                        }
                        if ui.button("复制 IP:端口").clicked() {
                            action = Some(Act::Copy(format!("{host}:{port}"), "IP:端口"));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("查看详情").clicked() {
                            action = Some(Act::Detail(i));
                            ui.close();
                        }
                    });
                }
            });
        if let Some(i) = right_clicked_row {
            self.selected_exit = Some(i);
        } else if let Some(i) = clicked_row {
            self.selected_exit = toggle_selection(self.selected_exit, i);
        }
        match action {
            Some(Act::Copy(text, what)) => {
                let ctx = ui.ctx().clone();
                self.copy_with_toast(&ctx, text, what);
            }
            Some(Act::Detail(i)) => self.detail_exit = Some(i),
            None => {}
        }
    }

    /// End-to-end true-connection section (v0.7.0) on the combine
    /// page: controls, baseline explanation, ranked results table.
    /// The baseline combination (no ProxyIP specified, path `/`)
    /// ranks in the same table/metric as pinned ProxyIPs.
    fn page_combine_e2e_section(&mut self, ui: &mut egui::Ui) {
        let idle = self.scan_state == ScanState::Idle;
        let running_e2e = self.job_kind == Some(TaskKind::E2e) && !idle;
        let mut start_clicked = false;
        let mut stop_clicked = false;
        let mut export_index: Option<usize> = None;
        let mut clicked_row: Option<usize> = None;
        let mut changed = false;
        let selected = self.selected_e2e;
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, "端到端实测组合（真连）");
                ui.add_space(SP3);
                let meta = if self.e2e_rows.is_empty() {
                    "工具自己当客户端真连：稳态往返排名，冷启动 TTFB 仅标注".to_string()
                } else {
                    self.e2e_meta.clone()
                };
                ui.label(RichText::new(meta).size(FONT_SMALL).color(TEXT_MUTED));
            });
            ui.add_space(SP2);
            ui.label(
                RichText::new(
                    "排名看稳态延迟：隧道建好后在同一连接内连续发 HEAD 往返，中位数/p95 与 V2rayN 当前延迟同量级；冷启动 TTFB 含 TCP+TLS+WS+VLESS+内层TLS 全部建连，只标注不排名。双达标按稳态判（中位≤130 且 p95<300）。出口用 WS 路径 /proxyip=<host:port> 按连接指定（部署版本是否支持以实测为准）；                     「Worker直连基线（不指定ProxyIP）」路径为 /，走 Worker 后台当前出口——后台未设 PROXYIP 时即 Worker 直连，设了则是后台出口。                     基线与各 ProxyIP 同表同口径排名，直连是否更快用实测回答。UUID 用导出页已存本机库的，不上传。",
                )
                .size(13.5)
                .color(TEXT_MUTED),
            );
            if crate::probe_e2e::parse_uuid(&self.settings.export_uuid).is_none() {
                ui.add_space(SP2);
                warn_banner(
                    ui,
                    "尚未填节点 UUID：先到配置导出页填入（只存本机数据库，重启自动回填），再回来跑端到端实测。",
                );
            }
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                form_label(ui, 68.0, "节点域名");
                let hint = if self.settings.export_domain.trim().is_empty() {
                    "你的 edgetunnel 域名".to_string()
                } else {
                    self.settings.export_domain.clone()
                };
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.settings.e2e_domain)
                            .desired_width(250.0)
                            .hint_text(hint),
                    )
                    .changed()
                {
                    changed = true;
                }
                form_label(ui, 68.0, "目标站");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.settings.e2e_target)
                            .desired_width(170.0)
                            .hint_text(DEFAULT_E2E_TARGET),
                    )
                    .changed()
                {
                    changed = true;
                }
                form_label(ui, 44.0, "并发");
                if ui
                    .add(egui::DragValue::new(&mut self.settings.e2e_concurrency).range(1..=16))
                    .changed()
                {
                    changed = true;
                }
                form_label(ui, 68.0, "每组合采样");
                if ui
                    .add(egui::DragValue::new(&mut self.settings.e2e_samples).range(1..=5))
                    .changed()
                {
                    changed = true;
                }
            });
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                if primary_button(
                    ui,
                    if running_e2e {
                        "端到端实测运行中…"
                    } else {
                        "开始端到端实测"
                    },
                    idle,
                )
                .clicked()
                {
                    start_clicked = true;
                }
                if secondary_button(ui, "停止实测", running_e2e).clicked() {
                    stop_clicked = true;
                }
                if ui.available_width() > 430.0 {
                    ui.add_space(SP2);
                    ui.label(
                        RichText::new(
                            "先筛入口（基线）→ Top 5 入口 ×（直连基线 + 各国 ProxyIP）矩阵",
                        )
                        .size(FONT_SMALL)
                        .color(TEXT_MUTED),
                    );
                }
            });
            if let Some(task) = &self.task {
                if task.kind == TaskKind::E2e {
                    ui.add_space(SP2);
                    segmented_progress(ui, &task.phases, task.current);
                }
            }
            ui.add_space(SP3);
            if self.e2e_rows.is_empty() {
                ui.label(
                    RichText::new(
                        "暂无端到端结果：先完成入口扫描（有出口测评数据时自动带入各国 ProxyIP；没有也能只测直连基线）。",
                    )
                    .size(FONT_BODY)
                    .color(TEXT_FAINT),
                );
            } else {
                // Ranked table: phase-1 matrix first (baseline in the
                // same ranking), then phase-0 screening rows.
                ui.horizontal(|ui| {
                    cell(ui, 40.0, Align::Min, "#", TEXT_FAINT, FONT_SMALL, true);
                    cell(ui, 200.0, Align::Min, "入口", TEXT_FAINT, FONT_SMALL, true);
                    cell(ui, 300.0, Align::Min, "出口", TEXT_FAINT, FONT_SMALL, true);
                    cell(
                        ui,
                        92.0,
                        Align::Max,
                        "稳态中位",
                        TEXT_FAINT,
                        FONT_SMALL,
                        true,
                    );
                    cell(
                        ui,
                        80.0,
                        Align::Max,
                        "稳态p95",
                        TEXT_FAINT,
                        FONT_SMALL,
                        true,
                    );
                    cell(
                        ui,
                        92.0,
                        Align::Max,
                        "冷启动TTFB",
                        TEXT_FAINT,
                        FONT_SMALL,
                        true,
                    );
                    cell(
                        ui,
                        64.0,
                        Align::Center,
                        "成功",
                        TEXT_FAINT,
                        FONT_SMALL,
                        true,
                    );
                    cell(
                        ui,
                        230.0,
                        Align::Min,
                        "阶段中位 TCP/TLS/WS/内层",
                        TEXT_FAINT,
                        FONT_SMALL,
                        true,
                    );
                    cell(ui, 150.0, Align::Min, "状态", TEXT_FAINT, FONT_SMALL, true);
                });
                egui::ScrollArea::vertical()
                    .id_salt("e2e_rows")
                    .max_height(300.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (i, m) in self.e2e_rows.iter().enumerate() {
                            let baseline = m.proxyip.is_none();
                            let row_color = if m.phase == 0 {
                                TEXT_FAINT
                            } else if baseline {
                                ACCENT
                            } else {
                                TEXT
                            };
                            let row_resp = ui.horizontal(|ui| {
                                cell(
                                    ui,
                                    40.0,
                                    Align::Min,
                                    &format!("{}", i + 1),
                                    row_color,
                                    FONT_TABLE,
                                    selected == Some(i),
                                );
                                cell(
                                    ui,
                                    200.0,
                                    Align::Min,
                                    &format!(
                                        "{}:{}（{}）{}",
                                        m.entry_ip,
                                        m.entry_port,
                                        m.colo.as_deref().unwrap_or("UNK"),
                                        if m.phase == 0 { " · 筛选" } else { "" }
                                    ),
                                    row_color,
                                    FONT_TABLE,
                                    selected == Some(i),
                                );
                                cell(
                                    ui,
                                    300.0,
                                    Align::Min,
                                    &m.exit_label(),
                                    row_color,
                                    FONT_TABLE,
                                    baseline && m.phase == 1,
                                );
                                cell(
                                    ui,
                                    92.0,
                                    Align::Max,
                                    &m.steady_median_ms
                                        .map(|v| format!("{v:.0}ms"))
                                        .unwrap_or_else(|| "—".to_string()),
                                    row_color,
                                    FONT_TABLE,
                                    true,
                                );
                                cell(
                                    ui,
                                    80.0,
                                    Align::Max,
                                    &m.steady_p95_ms
                                        .map(|v| format!("{v:.0}ms"))
                                        .unwrap_or_else(|| "—".to_string()),
                                    row_color,
                                    FONT_TABLE,
                                    false,
                                );
                                cell(
                                    ui,
                                    92.0,
                                    Align::Max,
                                    &m.median_ms
                                        .map(|v| format!("{v:.0}ms"))
                                        .unwrap_or_else(|| "—".to_string()),
                                    TEXT_MUTED,
                                    FONT_TABLE,
                                    false,
                                );
                                cell(
                                    ui,
                                    64.0,
                                    Align::Center,
                                    &format!("{}/{}", m.ok_count, m.attempts),
                                    row_color,
                                    FONT_TABLE,
                                    false,
                                );
                                let stage = |v: Option<f64>| {
                                    v.map(|x| format!("{x:.0}"))
                                        .unwrap_or_else(|| "—".to_string())
                                };
                                cell(
                                    ui,
                                    230.0,
                                    Align::Min,
                                    &format!(
                                        "{} / {} / {} / {} ms",
                                        stage(m.tcp_ms),
                                        stage(m.tls_ms),
                                        stage(m.ws_ms),
                                        stage(m.inner_ms)
                                    ),
                                    TEXT_MUTED,
                                    FONT_TABLE,
                                    false,
                                );
                                cell(
                                    ui,
                                    150.0,
                                    Align::Min,
                                    &match (&m.error, m.http_status) {
                                        (Some(e), Some(code)) if m.ok_count > 0 => {
                                            format!("HTTP {code} · 部分失败 {e} · 已降权")
                                        }
                                        (Some(e), _) => e.clone(),
                                        (None, Some(code)) if m.steady_dual_pass() => {
                                            format!("HTTP {code} · 稳态双达标")
                                        }
                                        (None, Some(code)) => format!("HTTP {code}"),
                                        (None, None) => "ok".to_string(),
                                    },
                                    if m.error.is_some() { WARN } else { TEXT_MUTED },
                                    FONT_TABLE,
                                    false,
                                );
                                if m.phase == 1
                                    && m.rank_ms().is_some()
                                    && ui.button("用此组合导出").clicked()
                                {
                                    export_index = Some(i);
                                }
                            });
                            if row_resp.response.interact(egui::Sense::click()).clicked() {
                                clicked_row = Some(i);
                            }
                        }
                    });
            }
        });
        if changed {
            self.save_settings();
        }
        if let Some(i) = clicked_row {
            self.selected_e2e = toggle_selection(self.selected_e2e, i);
        }
        if start_clicked {
            self.start_e2e();
        }
        if stop_clicked {
            self.cancel_job();
        }
        if let Some(i) = export_index {
            self.export_e2e_row(i);
        }
    }

    fn page_combine(&mut self, ui: &mut egui::Ui) {
        // Compact control strip: buttons + segmented progress (v0.6.1);
        // combination cards below own the rest of the page.
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                let idle = self.scan_state == ScanState::Idle;
                if primary_button(
                    ui,
                    if idle {
                        "一键全自动优化"
                    } else {
                        "优化运行中…"
                    },
                    idle,
                )
                .clicked()
                {
                    self.start_optimize();
                }
                if secondary_button(ui, "用现有数据计算组合", idle).clicked() {
                    self.compute_combinations();
                }
                if secondary_button(ui, "停止", self.scan_state == ScanState::Running).clicked() {
                    self.cancel_job();
                }
                if ui.available_width() > 430.0 {
                    ui.add_space(SP2);
                    ui.label(
                        RichText::new("入口 → 出口 → 组合，估算=入口实测+地区距离（非实测）")
                            .size(FONT_SMALL)
                            .color(TEXT_MUTED),
                    );
                }
            });
            ui.add_space(SP2);
            match &self.task {
                Some(task) if task.kind == TaskKind::Optimize || task.kind == TaskKind::E2e => {
                    segmented_progress(ui, &task.phases, task.current);
                }
                _ => segmented_progress(
                    ui,
                    &[
                        PhaseState {
                            label: "入口扫描".into(),
                            done: 0,
                            total: 0,
                        },
                        PhaseState {
                            label: "出口测评".into(),
                            done: 0,
                            total: 0,
                        },
                        PhaseState {
                            label: "组合计算".into(),
                            done: 0,
                            total: 0,
                        },
                    ],
                    0,
                ),
            }
        });
        ui.add_space(SP3);
        if !self.showing_sample && !self.entry_rows.is_empty() {
            let funnel = entry_funnel(&self.entry_rows);
            ui.label(
                RichText::new(funnel.line())
                    .size(13.5)
                    .strong()
                    .color(ACCENT),
            );
            ui.add_space(SP2);
            if funnel.verified_dual == 0 {
                warn_banner(
                    ui,
                    "当前没有「已验证 + 双达标」入口，下面的组合只是现有数据拼出的参考、不是推荐。下一步：确认验证域名填的是自己的 edgetunnel 域名；调大精测数量（如 300-500）再扫；或换时段重扫。组合池说明：只要有已验证入口，组合就只用已验证的（未验证的连不上，不进组合），所以候选可能只剩 1 个。",
                );
            }
            if let Some(diag) = funnel.reset_diagnosis(&self.settings.test_host) {
                warn_banner(ui, &diag);
            }
        }
        self.page_combine_e2e_section(ui);
        ui.add_space(SP3);
        ui.horizontal(|ui| {
            section_title(ui, "Top 5 组合推荐（估算）");
            ui.add_space(SP3);
            let meta = if self.combinations.is_empty() {
                "尚无组合：先完成入口扫描与出口测评，或点一键全自动优化".to_string()
            } else {
                self.combine_meta.clone()
            };
            ui.label(RichText::new(meta).size(FONT_SMALL).color(TEXT_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("左键选中 · 右键菜单")
                        .size(FONT_SMALL)
                        .color(TEXT_FAINT),
                );
            });
        });
        ui.add_space(SP2);
        let cards_h = ui.available_height().clamp(160.0, 520.0);
        enum Act {
            Copy(String, &'static str),
        }
        let mut action: Option<Act> = None;
        let mut clicked_card: Option<usize> = None;
        let mut right_clicked_card: Option<usize> = None;
        let selected = self.selected_combo;
        egui::ScrollArea::vertical()
            .id_salt("combine_cards")
            .max_height(cards_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, c) in self.combinations.iter().enumerate() {
                    let frame = egui::Frame::new()
                        .fill(if selected == Some(i) {
                            ROW_SELECTED
                        } else {
                            BG_CARD
                        })
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if selected == Some(i) {
                                ACCENT
                            } else {
                                BORDER_SOFT
                            },
                        ))
                        .corner_radius(egui::CornerRadius::same(RADIUS_CARD))
                        .inner_margin(egui::Margin::same(PANEL_PAD))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("组合 #{}", i + 1))
                                        .font(heading_font(19.0))
                                        .color(ACCENT),
                                );
                                ui.add_space(SP3);
                                ui.label(
                                    RichText::new(format!(
                                        "估算 {:.0}ms（入口实测+地区距离，非实测）· 综合评分 {:.0}",
                                        c.est_total_ms, c.score
                                    ))
                                    .size(FONT_BODY)
                                    .strong()
                                    .color(TEXT),
                                );
                            });
                            ui.add_space(SP2);
                            ui.label(
                                RichText::new(format!(
                                    "入口 {}:{}（落地 {}，中位数 {:.0}ms，p95 {}，{}） → 出口 {}（{}）",
                                    c.entry_ip,
                                    c.entry_port,
                                    match (&c.colo, &c.colo_note) {
                                        (Some(v), _) if !v.is_empty() && v != "UNK" => v.clone(),
                                        (_, Some(note)) => format!("未知（{note}）"),
                                        _ => "未知".to_string(),
                                    },
                                    c.entry_median_ms,
                                    c.entry_p95_ms
                                        .map(|v| format!("{v:.0}ms"))
                                        .unwrap_or_else(|| "暂无".to_string()),
                                    if crate::engine::acceptance_pass(
                                        c.entry_median_ms,
                                        c.entry_p95_ms
                                    ) {
                                        "双达标"
                                    } else {
                                        "未达标"
                                    },
                                    c.exit_host,
                                    c.exit_country.as_deref().unwrap_or("未知"),
                                ))
                                .size(FONT_BODY)
                                .color(TEXT),
                            );
                            ui.add_space(SP1);
                            ui.label(RichText::new(&c.bottleneck).size(13.5).color(
                                if c.bottleneck.starts_with("注意") {
                                    WARN
                                } else {
                                    TEXT_MUTED
                                },
                            ));
                        });
                    let resp = frame.response.interact(egui::Sense::click());
                    if resp.clicked() {
                        clicked_card = Some(i);
                    }
                    if resp.secondary_clicked() {
                        right_clicked_card = Some(i);
                    }
                    let summary = combo_summary_text(c);
                    let (_, _, edge) =
                        entry_copy_texts(&c.entry_ip, c.entry_port, c.colo.as_deref());
                    resp.context_menu(|ui| {
                        ui.set_min_width(220.0);
                        ui.label(
                            RichText::new(format!("组合 #{}", i + 1))
                                .size(13.5)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.separator();
                        if ui.button("复制组合摘要").clicked() {
                            action = Some(Act::Copy(summary.clone(), "组合摘要"));
                            ui.close();
                        }
                        if ui.button("复制入口 edgetunnel 行").clicked() {
                            action = Some(Act::Copy(edge.clone(), "edgetunnel 行"));
                            ui.close();
                        }
                    });
                    ui.add_space(SP3);
                }
                if self.combinations.is_empty() {
                    ui.label(
                        RichText::new("暂无组合数据")
                            .size(FONT_BODY)
                            .color(TEXT_FAINT),
                    );
                }
            });
        if let Some(i) = right_clicked_card {
            self.selected_combo = Some(i);
        } else if let Some(i) = clicked_card {
            self.selected_combo = toggle_selection(self.selected_combo, i);
        }
        if let Some(Act::Copy(text, what)) = action {
            let ctx = ui.ctx().clone();
            self.copy_with_toast(&ctx, text, what);
        }
    }

    fn page_config(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, "配置导出");
                ui.add_space(SP3);
                ui.label(
                    RichText::new("基于最近入口扫描生成文本，只复制不自动改配置 · 预览可拖选复制")
                        .size(FONT_SMALL)
                        .color(TEXT_MUTED),
                );
                if let Some(ip) = self.export_only_ip.clone() {
                    ui.add_space(SP3);
                    ui.label(
                        RichText::new(format!("已预选入口 {ip}"))
                            .size(13.5)
                            .strong()
                            .color(ACCENT),
                    );
                    if secondary_button(ui, "清除预选", true).clicked() {
                        self.export_only_ip = None;
                    }
                }
            });
            ui.add_space(SP3);
            // Compact form: format/top-n and format-specific fields share
            // rows; the preview below owns the panel (v0.6.1).
            ui.horizontal(|ui| {
                form_label(ui, 68.0, "导出格式");
                let before = self.settings.export_format;
                egui::ComboBox::from_id_salt("export_format")
                    .selected_text(self.settings.export_format.label())
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for f in [
                            ExportFormat::Edgetunnel,
                            ExportFormat::V2rayN,
                            ExportFormat::Clash,
                            ExportFormat::IpPort,
                        ] {
                            ui.selectable_value(&mut self.settings.export_format, f, f.label());
                        }
                    });
                if self.settings.export_format != before {
                    changed = true;
                }
                ui.add_space(SP3);
                form_label(ui, 52.0, "Top N");
                changed |= ui
                    .add_sized(
                        [84.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.export_top_n).range(1..=100),
                    )
                    .changed();
                for preset in [10usize, 20, 50] {
                    if ui
                        .selectable_label(
                            self.settings.export_top_n == preset,
                            RichText::new(preset.to_string()).size(13.5).color(TEXT),
                        )
                        .clicked()
                    {
                        self.settings.export_top_n = preset;
                        changed = true;
                    }
                }
                match self.settings.export_format {
                    ExportFormat::Edgetunnel => {
                        ui.add_space(SP3);
                        form_label(ui, 68.0, "行模板");
                        let r = ui.add_sized(
                            [250.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.export_template)
                                .hint_text(crate::export::DEFAULT_TEMPLATE)
                                .vertical_align(Align::Center),
                        );
                        changed |= r.lost_focus();
                    }
                    ExportFormat::V2rayN | ExportFormat::Clash => {
                        ui.add_space(SP3);
                        form_label(ui, 48.0, "域名");
                        let r = ui.add_sized(
                            [210.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.export_domain)
                                .hint_text("节点域名（SNI/Host）")
                                .vertical_align(Align::Center),
                        );
                        changed |= r.lost_focus();
                        ui.add_space(SP3);
                        form_label(ui, 48.0, "路径");
                        let r = ui.add_sized(
                            [110.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.export_path)
                                .hint_text("/")
                                .vertical_align(Align::Center),
                        );
                        changed |= r.lost_focus();
                    }
                    ExportFormat::IpPort => {}
                }
            });
            if matches!(
                self.settings.export_format,
                ExportFormat::V2rayN | ExportFormat::Clash
            ) {
                ui.add_space(SP2);
                ui.horizontal(|ui| {
                    form_label(ui, 68.0, "UUID");
                    let r = ui.add_sized(
                        [380.0, CTRL_H],
                        egui::TextEdit::singleline(&mut self.settings.export_uuid)
                            .password(true)
                            .hint_text("填入后存本机数据库，重启自动回填")
                            .vertical_align(Align::Center),
                    );
                    changed |= r.lost_focus();
                    ui.add_space(SP3);
                    if secondary_button(ui, "清除 UUID", !self.settings.export_uuid.is_empty())
                        .clicked()
                    {
                        self.settings.export_uuid.clear();
                        changed = true;
                    }
                    ui.add_space(SP3);
                    ui.label(
                        RichText::new("只存本机数据库，不上传、不进仓库")
                            .size(FONT_SMALL)
                            .color(TEXT_FAINT),
                    );
                });
            }
            ui.add_space(SP2);
            ui.horizontal(|ui| {
                form_label(ui, 92.0, "中位数上限");
                changed |= ui
                    .add_sized(
                        [84.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.export_max_ms)
                            .range(30..=1000)
                            .suffix(" ms"),
                    )
                    .changed();
                ui.add_space(SP3);
                changed |= ui
                    .checkbox(
                        &mut self.settings.export_include_unverified,
                        RichText::new("包含未验证/未达标入口（可能连不上或不稳定）")
                            .size(14.0)
                            .color(TEXT),
                    )
                    .changed();
                ui.add_space(SP3);
                ui.label(
                    RichText::new(format!(
                        "默认只导出已验证+双达标+WS 通过（与漏斗导出主组一致）；其余 {} 个{}",
                        self.unverified_count(),
                        if self.settings.export_include_unverified {
                            "将单独分组标注"
                        } else {
                            "已排除"
                        }
                    ))
                    .size(FONT_SMALL)
                    .color(WARN),
                );
            });
            ui.add_space(SP3);
            let entries = self.export_entries();
            let unverified = self.export_unverified_entries();
            let generated = self.build_export_text();
            ui.horizontal(|ui| {
                let can_copy = generated.is_ok();
                if primary_button(ui, "生成并复制全部", can_copy).clicked() {
                    if let Ok(text) = &generated {
                        let ctx = ui.ctx().clone();
                        self.copy_with_toast(
                            &ctx,
                            text.clone(),
                            &format!(
                                "{} 条{}配置",
                                entries.len() + unverified.len(),
                                self.settings.export_format.label()
                            ),
                        );
                        self.store.log_export_async(
                            crate::runtime::utc_now_string(),
                            self.settings.export_format.key().to_string(),
                            format!("{} entries", entries.len() + unverified.len()),
                        );
                    }
                }
                ui.add_space(SP3);
                ui.label(
                    RichText::new(match &generated {
                        Ok(_) if self.export_only_ip.is_some() => {
                            let any_ws_ok =
                                self.entry_rows.iter().any(|m| m.ws_ok == Some(true));
                            let primary = self
                                .entry_rows
                                .iter()
                                .find(|m| Some(&m.ip) == self.export_only_ip.as_ref())
                                .is_some_and(|m| m.export_primary(any_ws_ok));
                            if primary {
                                "预览：预选入口 1 个（已验证且双达标）· 拖选 + Ctrl+C，或右键复制"
                                    .to_string()
                            } else {
                                "预览：预选入口 1 个（未通过已验证/WS 门控，按你的选择导出，可能连不上）· 拖选 + Ctrl+C，或右键复制"
                                    .to_string()
                            }
                        }
                        Ok(_) => format!(
                            "预览：导出主组（已验证+双达标+WS 通过）{} 个{} · 拖选 + Ctrl+C，或右键复制",
                            entries.len(),
                            if unverified.is_empty() {
                                String::new()
                            } else {
                                format!(" + 其余 {} 个（单独分组）", unverified.len())
                            }
                        ),
                        Err(e) => e.clone(),
                    })
                    .size(13.5)
                    .color(if generated.is_ok() { TEXT_MUTED } else { WARN }),
                );
            });
            ui.add_space(SP3);
            // Selectable read-only preview (v0.6.1): stateful text so mouse
            // drag-selection + Ctrl+C work; edits revert to the generated
            // text. Right-click: copy all / copy selection.
            let generated_text = generated.clone().unwrap_or_else(|e| e);
            if generated_text != self.export_preview_cache {
                self.export_preview = generated_text.clone();
                self.export_preview_cache = generated_text;
                self.export_preview_selection.clear();
            } else if self.export_preview != self.export_preview_cache {
                self.export_preview = self.export_preview_cache.clone();
            }
            let preview_h = (ui.available_height() * 0.42).clamp(190.0, 320.0);
            let output = egui::TextEdit::multiline(&mut self.export_preview)
                .font(egui::FontId::monospace(13.5))
                .background_color(BG_INPUT)
                .text_color(TEXT)
                .desired_width(f32::INFINITY)
                .desired_rows(13)
                .show(ui);
            // Constrain height via a wrapping scroll area is handled by
            // TextEdit's own scrolling when sized; set explicit size:
            let _ = preview_h;
            if let Some(range) = output.cursor_range {
                let chars: Vec<char> = self.export_preview.chars().collect();
                let (a, b) = (
                    range.primary.index.min(chars.len()),
                    range.secondary.index.min(chars.len()),
                );
                let (lo, hi) = (a.min(b), a.max(b));
                self.export_preview_selection = chars[lo..hi].iter().collect();
            }
            let selection = self.export_preview_selection.clone();
            let full = self.export_preview.clone();
            let mut copy_action: Option<(String, &'static str)> = None;
            output.response.context_menu(|ui| {
                ui.set_min_width(200.0);
                if ui.button("复制全部").clicked() {
                    copy_action = Some((full.clone(), "全部预览文本"));
                    ui.close();
                }
                if ui
                    .add_enabled(!selection.is_empty(), egui::Button::new("复制选中"))
                    .clicked()
                {
                    copy_action = Some((selection.clone(), "选中文本"));
                    ui.close();
                }
            });
            if let Some((text, what)) = copy_action {
                let ctx = ui.ctx().clone();
                self.copy_with_toast(&ctx, text, what);
            }
        });
        ui.add_space(SP3);
        if let Some(banner) = self.monitor_banner.clone() {
            egui::Frame::new()
                .fill(WARN_BG)
                .stroke(egui::Stroke::new(1.0_f32, WARN_BORDER))
                .corner_radius(egui::CornerRadius::same(RADIUS_CTRL))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width() - 28.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&banner).size(14.0).color(WARN));
                        ui.add_space(SP3);
                        if secondary_button(ui, "一键生成新配置", true).clicked() {
                            let entries = self.export_entries();
                            match generate(
                                self.settings.export_format,
                                &entries,
                                &self.export_params(),
                            ) {
                                Ok(text) => {
                                    let ctx = ui.ctx().clone();
                                    self.copy_with_toast(&ctx, text, "新配置");
                                    self.store.log_export_async(
                                        crate::runtime::utc_now_string(),
                                        self.settings.export_format.key().to_string(),
                                        format!("{} entries (monitor)", entries.len()),
                                    );
                                }
                                Err(e) => self.status_note = e,
                            }
                        }
                        if secondary_button(
                            ui,
                            "一键全自动优化",
                            self.scan_state == ScanState::Idle,
                        )
                        .clicked()
                        {
                            self.start_optimize();
                        }
                    });
                });
            ui.add_space(SP3);
        }
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, "持续监控");
                ui.add_space(SP3);
                ui.label(
                    RichText::new("应用运行期间按间隔复测最优入口，劣化超阈值横幅提醒")
                        .size(FONT_SMALL)
                        .color(TEXT_MUTED),
                );
            });
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                changed |= ui
                    .checkbox(
                        &mut self.settings.monitor_enabled,
                        RichText::new("定时复测").size(FONT_BODY).color(TEXT),
                    )
                    .changed();
                ui.add_space(SP3);
                form_label(ui, 92.0, "间隔（分钟）");
                changed |= ui
                    .add_sized(
                        [84.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.monitor_interval_min)
                            .range(5..=240),
                    )
                    .changed();
                ui.add_space(SP3);
                form_label(ui, 92.0, "劣化阈值（%）");
                changed |= ui
                    .add_sized(
                        [84.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.monitor_threshold_pct)
                            .range(10..=200),
                    )
                    .changed();
                ui.add_space(SP3);
                let idle = self.scan_state == ScanState::Idle;
                if secondary_button(ui, "立即复测", idle).clicked() {
                    self.start_monitor();
                }
                ui.add_space(SP3);
                let countdown = if !self.settings.monitor_enabled {
                    "定时复测未启用".to_string()
                } else if self.scan_state != ScanState::Idle {
                    "任务运行中，复测排队等待".to_string()
                } else {
                    match self.next_monitor_at {
                        Some(at) => {
                            let remain = at.saturating_duration_since(Instant::now());
                            format!(
                                "下次复测 {:02}:{:02}",
                                remain.as_secs() / 60,
                                remain.as_secs() % 60
                            )
                        }
                        None => "下次复测即将排定".to_string(),
                    }
                };
                ui.label(RichText::new(countdown).size(13.5).color(TEXT_MUTED));
            });
            if let Some(task) = &self.task {
                if task.kind == TaskKind::Monitor {
                    ui.add_space(SP3);
                    segmented_progress(ui, &task.phases, task.current);
                }
            }
            ui.add_space(SP3);
            ui.label(
                RichText::new("监控日志")
                    .size(FONT_BODY)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(SP2);
            if self.monitor_logs.is_empty() {
                ui.label(RichText::new("暂无监控记录").size(13.5).color(TEXT_FAINT));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("monitor_logs")
                    .max_height(220.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (at, _kind, detail, degraded) in &self.monitor_logs {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(if *degraded { "劣化" } else { "正常" })
                                        .size(FONT_SMALL)
                                        .strong()
                                        .color(if *degraded { WARN } else { ACCENT }),
                                );
                                ui.label(
                                    RichText::new(format!("{at} · {detail}"))
                                        .size(13.0)
                                        .color(TEXT_MUTED),
                                );
                            });
                            ui.add_space(SP1);
                        }
                    });
            }
        });
        if changed {
            self.save_settings();
            self.status_note = "设置已保存到 SQLite".to_string();
        }
        if !self.status_note.is_empty() {
            ui.add_space(SP3);
            ui.label(RichText::new(&self.status_note).size(14.0).color(ACCENT));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_toggles() {
        assert_eq!(toggle_selection(None, 3), Some(3));
        assert_eq!(toggle_selection(Some(3), 3), None);
        assert_eq!(toggle_selection(Some(3), 5), Some(5));
    }

    #[test]
    fn preselected_entry_bypasses_primary_gates() {
        // Regression v0.6.6 field bug: dual-pass (53/54ms) but
        // unverified (http_ok=false, colo unknown) preselected entry
        // was filtered out of both export groups -> "暂无入口结果".
        let row = EntryMeasurement {
            ip: "172.64.52.246".into(),
            port: 443,
            tcp_samples_ms: vec![53.0],
            sample_errors: vec![None],
            tcp_median_ms: Some(53.0),
            tcp_p95_ms: Some(54.0),
            jitter_ms: Some(1.0),
            tls_ms: Some(479.0),
            http_ok: false,
            ws_ok: None,
            ws_error: None,
            download_mbps: Some(0.2),
            colo: None,
            score: Some(60.0),
            fine_done: true,
            alt_port_used: false,
            error: Some("trace:http".into()),
        };
        assert!(!row.export_primary(true));
        let e = preselected_export_entry(std::slice::from_ref(&row), "172.64.52.246")
            .expect("preselected row must resolve");
        assert_eq!(e.ip, "172.64.52.246");
        assert_eq!(e.port, 443);
        assert_eq!(e.tcp_median_ms, Some(53.0));
        // Missing IP resolves to None (accurate error upstream).
        assert!(preselected_export_entry(&[row], "104.0.0.1").is_none());
    }

    #[test]
    fn export_uuid_persists_in_local_settings() {
        // v0.6.8 user request: UUID stored in local SQLite settings,
        // restored on restart, clearable. Fake UUID only in tests.
        let db = DbHandle::open_in_memory().unwrap();
        let mut settings = Settings::load(&db);
        assert_eq!(settings.export_uuid, "");
        settings.export_uuid = "00000000-0000-4000-8000-000000000001".to_string();
        settings.save(&db);
        let restored = Settings::load(&db);
        assert_eq!(restored.export_uuid, "00000000-0000-4000-8000-000000000001");
        let mut cleared = restored;
        cleared.export_uuid.clear();
        cleared.save(&db);
        assert_eq!(Settings::load(&db).export_uuid, "");
    }

    #[test]
    fn funnel_export_primary_applies_ws_gate() {
        // Field question: funnel verified+dual = 3 but export preview
        // showed 2. The third entry's WS probe did not pass while
        // others proved WS, so the export primary gate demotes it.
        let mk = |ip: &str, ws_ok: Option<bool>| EntryMeasurement {
            ip: ip.into(),
            port: 443,
            tcp_samples_ms: vec![50.0],
            sample_errors: vec![None],
            tcp_median_ms: Some(50.0),
            tcp_p95_ms: Some(60.0),
            jitter_ms: Some(1.0),
            tls_ms: Some(400.0),
            http_ok: true,
            ws_ok,
            ws_error: None,
            download_mbps: Some(1.0),
            colo: Some("HKG".into()),
            score: Some(80.0),
            fine_done: true,
            alt_port_used: false,
            error: None,
        };
        let rows = vec![
            mk("192.0.2.1", Some(true)),
            mk("192.0.2.2", Some(true)),
            mk("192.0.2.3", Some(false)),
        ];
        let f = entry_funnel(&rows);
        assert_eq!(f.verified_dual, 3);
        assert_eq!(f.export_primary, 2);
        assert!(f.line().contains("导出主组 2"));
    }

    #[test]
    fn entry_copy_payloads() {
        let (ip, ipport, edge) = entry_copy_texts("172.64.1.2", 443, Some("NRT"));
        assert_eq!(ip, "172.64.1.2");
        assert_eq!(ipport, "172.64.1.2:443");
        assert_eq!(edge, "172.64.1.2:443#NRT");
        let (_, _, edge) = entry_copy_texts("172.64.1.2", 8443, None);
        assert_eq!(edge, "172.64.1.2:8443#CF");
    }

    #[test]
    fn combo_summary_contains_both_legs() {
        let c = Combination {
            entry_ip: "172.64.1.2".into(),
            entry_port: 443,
            colo: Some("NRT".into()),
            colo_note: None,
            entry_median_ms: 41.0,
            entry_p95_ms: Some(90.0),
            exit_host: "proxyip.example.net".into(),
            exit_country: Some("SG".into()),
            exit_ip: None,
            est_total_ms: 132.0,
            score: 88.0,
            bottleneck: String::new(),
        };
        let s = combo_summary_text(&c);
        assert!(s.contains("172.64.1.2:443"));
        assert!(s.contains("proxyip.example.net"));
        assert!(s.contains("132ms"));
    }
    #[test]
    fn e2e_settings_persist() {
        let db = DbHandle::open_in_memory().unwrap();
        let mut settings = Settings::load(&db);
        assert_eq!(settings.e2e_domain, "");
        assert_eq!(settings.e2e_target, DEFAULT_E2E_TARGET);
        assert_eq!(settings.e2e_concurrency, 4);
        assert_eq!(settings.e2e_samples, 3);
        settings.e2e_domain = "node.example.com".to_string();
        settings.e2e_target = "example.org".to_string();
        settings.e2e_concurrency = 8;
        settings.e2e_samples = 5;
        settings.save(&db);
        let restored = Settings::load(&db);
        assert_eq!(restored.e2e_domain, "node.example.com");
        assert_eq!(restored.e2e_target, "example.org");
        assert_eq!(restored.e2e_concurrency, 8);
        assert_eq!(restored.e2e_samples, 5);
    }

    #[test]
    fn e2e_baseline_ranks_with_proxyips() {
        // The no-ProxyIP baseline is a first-class combination in the
        // same ranking: a faster baseline outranks pinned ProxyIPs,
        // and phase-0 screening rows sort after the phase-1 matrix.
        let mk = |proxyip: Option<&str>, phase: u8, median: Option<f64>| E2eMeasurement {
            entry_ip: "192.0.2.1".into(),
            entry_port: 443,
            colo: Some("HKG".into()),
            proxyip: proxyip.map(|v| v.to_string()),
            proxy_country: proxyip.map(|_| "SG".to_string()),
            phase,
            target_host: DEFAULT_E2E_TARGET.into(),
            samples_ms: Vec::new(),
            median_ms: median.map(|v| v + 1300.0),
            steady_samples_ms: Vec::new(),
            steady_median_ms: median,
            steady_p95_ms: median,
            priority_tier: 9,
            p95_ms: median,
            ok_count: usize::from(median.is_some()),
            attempts: 1,
            tcp_ms: None,
            tls_ms: None,
            ws_ms: None,
            inner_ms: None,
            http_status: median.map(|_| 200),
            error: median.is_none().then(|| "ws:closed".to_string()),
        };
        let mut rows = vec![
            mk(Some("proxyip.sg.example.net:443"), 1, Some(216.0)),
            mk(None, 0, Some(120.0)),
            mk(None, 1, Some(180.0)),
            mk(Some("proxyip.jp.example.net:443"), 1, None),
        ];
        sort_e2e_rows(&mut rows);
        assert_eq!(rows[0].proxyip, None, "faster baseline ranks first");
        // Ranking is by steady-state median; cold TTFB (+1300 here)
        // must not influence order.
        assert_eq!(rows[0].steady_median_ms, Some(180.0));
        assert_eq!(rows[1].steady_median_ms, Some(216.0));
        assert!(rows[2].steady_median_ms.is_none(), "failed matrix row next");
        assert_eq!(rows[3].phase, 0, "screening row last");
    }

    #[test]
    fn e2e_candidates_prefer_dual_hkg_over_slow_lax() {
        // Regression v0.7.1 field report: matrix was all 190ms LAX
        // entries; the 49ms HKG verified+dual entry never advanced.
        let mk = |ip: &str, colo: &str, median: f64, p95: f64, score: f64| EntryMeasurement {
            ip: ip.into(),
            port: 443,
            tcp_samples_ms: vec![median],
            sample_errors: vec![None],
            tcp_median_ms: Some(median),
            tcp_p95_ms: Some(p95),
            jitter_ms: Some(1.0),
            tls_ms: Some(120.0),
            http_ok: true,
            ws_ok: Some(true),
            ws_error: None,
            download_mbps: Some(10.0),
            colo: Some(colo.into()),
            score: Some(score),
            fine_done: true,
            alt_port_used: false,
            error: None,
        };
        // LAX rows carry a higher raw score (download/TLS) on purpose.
        let mut rows: Vec<_> = (0..12)
            .map(|i| mk(&format!("192.0.2.{}", i + 1), "LAX", 190.0, 260.0, 99.0))
            .collect();
        rows.push(mk("198.51.100.1", "HKG", 49.0, 50.0, 60.0));
        let picked = select_e2e_candidates(&rows, 12);
        assert_eq!(picked[0].entry_ip, "198.51.100.1");
        assert_eq!(picked[0].priority_tier, 0);
        assert!(picked.iter().any(|c| c.colo.as_deref() == Some("HKG")));
    }

    #[test]
    fn theme_is_dark_in_both_egui_slots() {
        // Regression (v0.6.1 Windows field report): egui follows the OS
        // theme and keeps separate dark/light styles; writing only the
        // current slot left menus/popups/inputs white on light-mode
        // Windows. Both slots must carry the design system.
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let v = &ctx.style_of(theme).visuals;
            assert!(v.dark_mode, "{theme:?} slot must be dark");
            assert_eq!(v.panel_fill, BG_PANEL);
            assert_eq!(v.window_fill, BG_APP);
            assert_eq!(v.text_edit_bg_color, Some(BG_INPUT));
            assert_eq!(
                v.widgets.inactive.bg_fill,
                Color32::from_rgb(0x24, 0x2C, 0x5E)
            );
            assert_eq!(v.widgets.open.bg_fill, BG_HOVER);
            assert_eq!(v.selection.bg_fill, BG_SELECTED);
        }
    }
}
