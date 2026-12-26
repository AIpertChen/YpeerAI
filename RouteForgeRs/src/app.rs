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
use crate::probe_exit::{
    parse_targets, ExitMeasurement, ExitScanParams, DEFAULT_EXIT_SOURCES, DEFAULT_TARGETS,
};
use crate::runtime::{ExitSummary, JobEvent, JobHandle, ScanSummary, WorkerRuntime};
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
    pub const SP5: f32 = 24.0;
    pub const PAGE_PAD_X: f32 = 24.0;
    pub const PAGE_PAD_Y: f32 = 20.0;
    pub const PANEL_PAD: i8 = 18;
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
    pub const CTRL_H: f32 = 36.0;
    pub const NAV_ITEM_H: f32 = 58.0;
    pub const ROW_H: f32 = 30.0;
    // Colors: layered blue-violet backgrounds, cyan/violet neon accents
    pub const BG_APP: Color32 = Color32::from_rgb(0x0E, 0x12, 0x2C);
    pub const BG_PANEL: Color32 = Color32::from_rgb(0x13, 0x18, 0x38);
    pub const BG_CARD: Color32 = Color32::from_rgb(0x1C, 0x23, 0x4E);
    pub const BG_INPUT: Color32 = Color32::from_rgb(0x0B, 0x0F, 0x27);
    pub const BG_HOVER: Color32 = Color32::from_rgb(0x2B, 0x34, 0x6E);
    pub const BG_SELECTED: Color32 = Color32::from_rgb(0x3A, 0x31, 0x8C);
    pub const ROW_ALT: Color32 = Color32::from_rgb(0x16, 0x1C, 0x42);
    pub const BORDER: Color32 = Color32::from_rgb(0x36, 0x42, 0x84);
    pub const BORDER_SOFT: Color32 = Color32::from_rgb(0x26, 0x2F, 0x5E);
    pub const TEXT: Color32 = Color32::from_rgb(0xED, 0xF0, 0xFF);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9D, 0xA7, 0xCC);
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x6E, 0x78, 0xA3);
    pub const ACCENT: Color32 = Color32::from_rgb(0x38, 0xE1, 0xFF);
    pub const ACCENT2: Color32 = Color32::from_rgb(0x9D, 0x7B, 0xFF);
    pub const PRIMARY_FILL: Color32 = Color32::from_rgb(0x5B, 0x4B, 0xD6);
    pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xBE, 0x5C);
    pub const WARN_BG: Color32 = Color32::from_rgb(0x33, 0x27, 0x12);
    pub const WARN_BORDER: Color32 = Color32::from_rgb(0x6E, 0x52, 0x1C);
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
}

impl TaskKind {
    fn label(self) -> &'static str {
        match self {
            TaskKind::Entry => "入口扫描",
            TaskKind::Exit => "出口测评",
            TaskKind::Optimize => "一键优化",
            TaskKind::Monitor => "监控复测",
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
    /// Node UUID for export generation. Deliberately never persisted.
    export_uuid: String,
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
    next_monitor_at: Option<Instant>,
    monitor_banner: Option<String>,
    monitor_logs: Vec<(String, String, String, bool)>,
    history_entry: Vec<(String, f64)>,
    history_combine: Vec<(String, f64)>,
    trend_combine: bool,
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
                        download_mbps: r.download_mbps,
                        colo: r.colo,
                        score: r.score,
                        fine_done: r.tls_ms.is_some(),
                        error: None,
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
        // Restore most recent exit results, if any.
        let exit_rows: Vec<ExitMeasurement> = store
            .latest_exit_results(200)
            .unwrap_or_default()
            .into_iter()
            .map(|r| ExitMeasurement {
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
            .map(|r| Combination {
                entry_ip: r.entry_ip,
                entry_port: r.entry_port,
                colo: r.colo,
                entry_median_ms: r.entry_median_ms,
                exit_host: r.exit_host,
                exit_country: r.exit_country,
                exit_ip: r.exit_ip,
                est_total_ms: r.est_total_ms,
                score: r.score,
                bottleneck: r.bottleneck,
            })
            .collect();
        let combine_meta = if combinations.is_empty() {
            String::new()
        } else {
            "已从 SQLite 恢复最近一次组合推荐（预估总延迟为模型估算）".to_string()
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
            export_uuid: String::new(),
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
            next_monitor_at: None,
            monitor_banner: None,
            monitor_logs,
            history_entry,
            history_combine,
            trend_combine: false,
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
                        Some(ms) if ms <= 130.0 => {
                            format!("最优中位数 {ms:.0}ms ≤ 130ms，达标 ✓")
                        }
                        Some(ms) => format!("最优中位数 {ms:.0}ms > 130ms，未达标"),
                        None => "无可用入口".to_string(),
                    };
                    self.status_note = format!(
                        "{}入口扫描完成：候选 {}，可用 {}，精测 {}，耗时 {:.1}s。{}（p95 {}，只记录）",
                        if summary.cancelled { "已停止。" } else { "" },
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
            "一键优化完成 · {} 个组合 · 最优预估 {}",
            self.combinations.len(),
            self.combinations
                .first()
                .map(|c| format!("{:.0}ms", c.est_total_ms))
                .unwrap_or_else(|| "暂无".into())
        );
    }

    /// Compute Top-5 combinations from current entry/exit rows and
    /// persist them (combine run in SQLite).
    fn compute_combinations(&mut self) {
        let entries: Vec<EntryCand> = self
            .entry_rows
            .iter()
            .filter_map(|m| {
                m.tcp_median_ms.map(|median_ms| EntryCand {
                    ip: m.ip.clone(),
                    port: m.port,
                    colo: m.colo.clone(),
                    median_ms,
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
                target_avg_ms: m.target_avg_ms(),
                score: m.score.unwrap_or(0.0),
            })
            .collect();
        self.combinations = combine(&entries, &exits, 5);
        if self.combinations.is_empty() {
            self.combine_meta =
                "暂无可组合数据：需要入口扫描结果 + 出口目标矩阵结果（出口精测成功）".to_string();
            self.status_note = self.combine_meta.clone();
            return;
        }
        self.combine_meta = format!(
            "基于 {} 个入口 × {} 个出口计算 · 预估总延迟为模型估算，验收仍看入口实测中位数",
            entries.len(),
            exits.len()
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

    /// Top-N measured entries for export (empty before the first scan).
    fn export_entries(&self) -> Vec<ExportEntry> {
        if self.showing_sample {
            return Vec::new();
        }
        self.entry_rows
            .iter()
            .filter(|m| m.tcp_median_ms.is_some())
            .take(self.settings.export_top_n.max(1))
            .map(|m| ExportEntry {
                ip: m.ip.clone(),
                port: m.port,
                colo: m.colo.clone(),
                tcp_median_ms: m.tcp_median_ms,
            })
            .collect()
    }

    fn export_params(&self) -> ExportParams {
        ExportParams {
            domain: self.settings.export_domain.clone(),
            uuid: self.export_uuid.clone(),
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

pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_APP;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.faint_bg_color = BG_CARD;
    visuals.code_bg_color = BG_INPUT;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = BG_SELECTED;
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT2);
    visuals.override_text_color = Some(TEXT);
    visuals.window_corner_radius = egui::CornerRadius::same(RADIUS_CARD);
    visuals.menu_corner_radius = egui::CornerRadius::same(10);
    visuals.window_stroke = egui::Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = Color32::from_rgb(0xFF, 0x7A, 0x90);
    // Widget states: rest / hover / pressed / open, clearly separated.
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
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(SP3, SP2);
    style.spacing.button_padding = egui::vec2(SP4, SP2);
    style.spacing.window_margin = egui::Margin::same(14);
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
    ctx.set_style(style);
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
        (Color32::from_rgb(0x2E, 0x35, 0x63), TEXT_MUTED)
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
            .min_size(egui::vec2(232.0, 44.0)),
    )
}

fn secondary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(FONT_BODY).color(TEXT))
            .corner_radius(egui::CornerRadius::same(10))
            .min_size(egui::vec2(104.0, 44.0)),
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
    ui.painter().text(pos, anchor, text, font, color);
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

/// Custom progress bar: track + proportional fill (no knob at 0%).
fn progress_bar(ui: &mut egui::Ui, fraction: f32, text: &str) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 11.0, BG_INPUT);
    painter.rect_stroke(
        rect,
        11.0,
        egui::Stroke::new(1.0_f32, BORDER_SOFT),
        egui::StrokeKind::Inside,
    );
    let frac = fraction.clamp(0.0, 1.0);
    if frac > 0.0 {
        let fill = egui::Rect::from_min_size(
            rect.min,
            egui::vec2((rect.width() * frac).max(22.0), rect.height()),
        );
        painter.rect_filled(fill, 11.0, ACCENT2);
    }
    painter.text(
        egui::pos2(rect.left() + SP3, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(13.5),
        TEXT,
    );
}

/// Segmented phase progress: completed phases get a check, the current
/// phase is highlighted with its own bar and counts, pending phases are
/// faint. Used on entry/exit/combine/monitor pages.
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
                            if done_phase { "✓ " } else { "" },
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
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(seg_w, 8.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 4.0, BG_INPUT);
                let frac = if done_phase { 1.0 } else { phase.fraction() };
                if frac > 0.0 {
                    let fill = egui::Rect::from_min_size(
                        rect.min,
                        egui::vec2((rect.width() * frac).max(8.0), rect.height()),
                    );
                    painter.rect_filled(fill, 4.0, bar_color);
                }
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
            ui.set_min_height(96.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(13.0).color(TEXT_MUTED));
                ui.add_space(SP2);
                // Fixed-height value slot: big numbers share one baseline
                // across cards regardless of glyph shape.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 40.0),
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
                ui.label(RichText::new(sub).size(FONT_SMALL).color(TEXT_MUTED));
            });
        });
}

fn fmt_ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.0}ms"))
        .unwrap_or_else(|| "—".to_string())
}

fn entry_row_strings(rank: usize, m: &EntryMeasurement) -> [String; 9] {
    [
        rank.to_string(),
        m.ip.clone(),
        m.port.to_string(),
        fmt_ms(m.tcp_median_ms),
        fmt_ms(m.tcp_p95_ms),
        fmt_ms(m.tls_ms),
        m.download_mbps
            .map(|s| format!("{s:.1}MB/s"))
            .unwrap_or_else(|| "—".to_string()),
        m.colo.clone().unwrap_or_else(|| "—".to_string()),
        m.score
            .map(|s| format!("{s:.0}"))
            .unwrap_or_else(|| "—".to_string()),
    ]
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
                        ui.allocate_exact_size(egui::vec2(5.0, 44.0), egui::Sense::hover());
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
                ui.add_space(SP4);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.page {
                        Page::Dashboard => self.page_dashboard(ui),
                        Page::EntryScan => self.page_entry(ui),
                        Page::ExitTest => self.page_exit(ui),
                        Page::Combine => self.page_combine(ui),
                        Page::ConfigMonitor => self.page_config(ui),
                    });
            });
    }
}

impl RouteForgeApp {
    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("status_bar")
            .exact_height(92.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT)),
            )
            .show(ctx, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.horizontal_centered(|ui| {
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
                            // Right-aligned data-file name (full path on hover).
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let name = self
                                    .store
                                    .path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("数据文件 {name}"))
                                        .size(FONT_SMALL)
                                        .color(TEXT_FAINT),
                                )
                                .on_hover_text(self.store.path.display().to_string());
                            });
                        });
                    },
                );
                ui.add_space(SP2);
                // Global task progress: visible on every page.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.horizontal_centered(|ui| match &self.task {
                            Some(task) => {
                                let phase = task.phases.get(task.current);
                                let phase_label =
                                    phase.map(|p| p.label.clone()).unwrap_or_default();
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        task.kind.label(),
                                        phase_label
                                    ))
                                    .size(13.5)
                                    .strong()
                                    .color(ACCENT),
                                );
                                ui.add_space(SP2);
                                let bar_w = 360.0;
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(bar_w, 10.0),
                                    egui::Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.rect_filled(rect, 5.0, BG_INPUT);
                                if task.overall > 0.0 {
                                    let fill = egui::Rect::from_min_size(
                                        rect.min,
                                        egui::vec2(
                                            (rect.width() * task.overall).max(10.0),
                                            rect.height(),
                                        ),
                                    );
                                    painter.rect_filled(fill, 5.0, ACCENT2);
                                }
                                ui.add_space(SP2);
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
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                                });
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
                        });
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
                .last_summary
                .as_ref()
                .and_then(|s| s.best_median_ms)
                .or_else(|| self.latest_run.as_ref().and_then(|r| r.best_tcp_median_ms));
            match (median, self.entry_rows.first()) {
                (Some(ms), Some(best)) => Some((
                    format!("{ms:.0} ms"),
                    format!(
                        "{} · 落地 {} · 中位数验收 ≤130ms",
                        best.ip,
                        best.colo.as_deref().unwrap_or("未知")
                    ),
                )),
                _ => None,
            }
        };
        let best_exit = self.exit_rows.iter().find(|m| m.tcp_median_ms.is_some());
        let best_combo = self.combinations.first();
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
                    "最优出口（实测）",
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
            match best_combo {
                Some(c) => stat_card(
                    &mut cols[2],
                    "组合预估总延迟",
                    &format!("{:.0} ms", c.est_total_ms),
                    &format!(
                        "{} → {}（模型估算）",
                        c.colo.as_deref().unwrap_or("入口"),
                        c.exit_country.as_deref().unwrap_or("出口")
                    ),
                    ACCENT,
                ),
                None => stat_card(
                    &mut cols[2],
                    "组合预估总延迟",
                    "暂无",
                    "组合计算后显示",
                    ACCENT,
                ),
            }
            match best_combo {
                Some(c) => stat_card(
                    &mut cols[3],
                    "综合评分",
                    &format!("{:.0}", c.score),
                    "入口 × 出口加权",
                    ACCENT2,
                ),
                None => stat_card(&mut cols[3], "综合评分", "暂无", "入口 × 出口加权", ACCENT2),
            }
        });
        ui.add_space(SP5);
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
        ui.add_space(SP5);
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
        });
        ui.add_space(SP5);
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
                .selectable_label(self.trend_combine, "组合预估")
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
                ui.allocate_exact_size(egui::vec2(width, 210.0), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            for i in 1..4 {
                let y = rect.top() + rect.height() * i as f32 / 4.0;
                painter.line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                    egui::Stroke::new(1.0_f32, BORDER_SOFT),
                );
            }
            if series.len() >= 2 {
                let values: Vec<f64> = series.iter().map(|(_, v)| *v).collect();
                let min = values.iter().cloned().fold(f64::MAX, f64::min);
                let max = values.iter().cloned().fold(f64::MIN, f64::max);
                let span = (max - min).max(10.0);
                let pts_raw: Vec<(f32, f32)> = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        (
                            i as f32 / (values.len() - 1) as f32,
                            1.0 - ((v - min) / span) as f32,
                        )
                    })
                    .collect();
                let pts: Vec<egui::Pos2> = decimate(&pts_raw, 120)
                    .iter()
                    .map(|(x, y)| {
                        egui::pos2(
                            rect.left() + 12.0 + x * (rect.width() - 24.0),
                            rect.top() + 18.0 + y * (rect.height() - 44.0),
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
                            "组合预估总延迟"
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
        panel(ui, |ui| {
            section_title(ui, "扫描参数");
            ui.label(
                RichText::new("自动保存到 SQLite，重启不丢")
                    .size(FONT_SMALL)
                    .color(TEXT_MUTED),
            );
            ui.add_space(SP4);
            // Two label+control pairs per row; label column and control
            // height are fixed tokens so rows align exactly.
            let label_w = 96.0;
            let ctrl_w = 132.0;
            for row in 0..3 {
                ui.horizontal(|ui| {
                    let (l1, l2) = match row {
                        0 => ("候选数量", "并发"),
                        1 => ("端口", "显示 Top N"),
                        _ => ("精测数量", "测试域名"),
                    };
                    form_label(ui, label_w, l1);
                    changed |= match row {
                        0 => ui
                            .add_sized(
                                [ctrl_w, CTRL_H],
                                egui::DragValue::new(&mut self.settings.candidate_count)
                                    .range(100..=20000)
                                    .speed(50),
                            )
                            .changed(),
                        1 => ui
                            .add_sized(
                                [ctrl_w, CTRL_H],
                                egui::DragValue::new(&mut self.settings.port).range(1..=65535),
                            )
                            .changed(),
                        _ => ui
                            .add_sized(
                                [ctrl_w, CTRL_H],
                                egui::DragValue::new(&mut self.settings.fine_count)
                                    .range(10..=500)
                                    .speed(5),
                            )
                            .changed(),
                    };
                    let used = (label_w + ctrl_w) * 2.0 + SP5;
                    let gap = (ui.available_width() - used).max(SP5);
                    ui.add_space(gap);
                    form_label(ui, label_w, l2);
                    changed |= match row {
                        0 => ui
                            .add_sized(
                                [ctrl_w, CTRL_H],
                                egui::DragValue::new(&mut self.settings.concurrency)
                                    .range(10..=1000)
                                    .speed(5),
                            )
                            .changed(),
                        1 => ui
                            .add_sized(
                                [ctrl_w, CTRL_H],
                                egui::DragValue::new(&mut self.settings.top_n).range(5..=100),
                            )
                            .changed(),
                        _ => {
                            let resp = ui.add_sized(
                                [ctrl_w + 68.0, CTRL_H],
                                egui::TextEdit::singleline(&mut self.settings.test_host)
                                    .vertical_align(Align::Center),
                            );
                            resp.lost_focus()
                        }
                    };
                });
                ui.add_space(SP2);
            }
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                let idle = self.scan_state == ScanState::Idle;
                let label = if idle { "开始扫描" } else { "扫描中…" };
                if primary_button(ui, label, idle).clicked() {
                    self.start_entry_scan();
                }
                ui.add_space(SP3);
                let stop_enabled = self.scan_state == ScanState::Running;
                if secondary_button(ui, "停止", stop_enabled).clicked() {
                    self.cancel_job();
                }
            });
            ui.add_space(SP2);
            ui.label(
                RichText::new("两阶段扫描：TCP 粗筛 → TLS/下载精测，结果流式写入 SQLite，界面不卡")
                    .size(13.5)
                    .color(TEXT_MUTED),
            );
            ui.add_space(SP4);
            let progress_text = match self.scan_state {
                ScanState::Idle => "进度：未开始".to_string(),
                ScanState::Running => format!("扫描中 {:.0}%", self.progress * 100.0),
                ScanState::Cancelling => "正在停止…".to_string(),
            };
            progress_bar(ui, self.progress, &progress_text);
            ui.add_space(SP3);
            match &self.task {
                Some(task) if task.kind == TaskKind::Entry || task.kind == TaskKind::Optimize => {
                    segmented_progress(ui, &task.phases, task.current);
                }
                _ => {
                    segmented_progress(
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
                    );
                }
            }
        });
        if changed {
            self.save_settings();
            self.status_note = "参数已保存到 SQLite".to_string();
        }
        if !self.status_note.is_empty() {
            ui.add_space(SP2);
            ui.label(RichText::new(&self.status_note).size(14.0).color(ACCENT));
        }
        ui.add_space(SP5);
        section_title(ui, "入口排名");
        ui.add_space(SP3);
        if self.showing_sample {
            sample_banner(
                ui,
                "下表 2000 行为版式示例（虚拟化渲染演示），不是真实测量结果；点开始扫描后替换为实测排名。",
            );
        } else if !self.scan_meta.is_empty() {
            ui.label(RichText::new(&self.scan_meta).size(13.5).color(TEXT_MUTED));
            ui.add_space(SP3);
        }
        self.entry_table(ui);
    }

    fn entry_table(&self, ui: &mut egui::Ui) {
        // Column spec: (header, base width, alignment). Widths scale with
        // the window so the table never drifts or overflows.
        let spec: [(&str, f32, Align); 9] = [
            ("排名", 56.0, Align::Center),
            ("入口 IP", 156.0, Align::Min),
            ("端口", 64.0, Align::Center),
            ("TCP 中位", 124.0, Align::Max),
            ("TCP p95", 124.0, Align::Max),
            ("TLS", 112.0, Align::Max),
            ("下载", 132.0, Align::Max),
            ("落地", 72.0, Align::Center),
            ("评分", 92.0, Align::Center),
        ];
        let base_total: f32 = spec.iter().map(|c| c.1).sum();
        let scale = (ui.available_width() / base_total).clamp(0.72, 1.12);
        let widths: Vec<f32> = spec.iter().map(|c| c.1 * scale).collect();

        // Header band.
        egui::Frame::new()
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
            });
        ui.add_space(SP1);
        // Rows to display: sample before first scan; real results after
        // (live top-100 while scanning, Top N once finished).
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
        // Virtualized: only visible rows are drawn, thousands stay 60fps.
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H + 4.0, display_rows.len(), |ui, range| {
                for i in range {
                    let row = &display_rows[i];
                    let fill = if i % 2 == 0 {
                        Color32::TRANSPARENT
                    } else {
                        ROW_ALT
                    };
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for (ci, ((_, _, align), (text, w))) in
                                    spec.iter().zip(row.iter().zip(widths.iter())).enumerate()
                                {
                                    let color = if ci == 7 { ACCENT2 } else { TEXT };
                                    cell(ui, *w, *align, text, color, FONT_TABLE, false);
                                }
                            });
                        });
                }
            });
    }

    fn page_exit(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        panel(ui, |ui| {
            section_title(ui, "出口源与目标");
            ui.label(
                RichText::new(
                    "ProxyIP 按 SNI 转发到 Cloudflare 站点；默认源为社区公开域名（未在本机验证可达，首跑即验证，失败逐条显示）",
                )
                .size(FONT_SMALL)
                .color(TEXT_MUTED),
            );
            ui.add_space(SP4);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("ProxyIP 源（每行 host:port#国家）")
                            .size(13.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(SP1);
                    let r = ui.add_sized(
                        [430.0, 118.0],
                        egui::TextEdit::multiline(&mut self.settings.exit_sources)
                            .font(egui::FontId::monospace(13.0)),
                    );
                    changed |= r.lost_focus();
                });
                ui.add_space(SP4);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("远程源 URL（可选，每行一个 https）")
                            .size(13.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(SP1);
                    let r = ui.add_sized(
                        [360.0, 52.0],
                        egui::TextEdit::multiline(&mut self.settings.exit_source_urls)
                            .hint_text("https://example.com/proxyip.txt")
                            .font(egui::FontId::monospace(13.0)),
                    );
                    changed |= r.lost_focus();
                    ui.add_space(SP3);
                    ui.label(
                        RichText::new("目标站（逗号分隔）")
                            .size(13.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(SP1);
                    let r = ui.add_sized(
                        [360.0, CTRL_H],
                        egui::TextEdit::singleline(&mut self.settings.exit_targets)
                            .vertical_align(Align::Center),
                    );
                    changed |= r.lost_focus();
                });
            });
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                form_label(ui, 96.0, "精测数量");
                changed |= ui
                    .add_sized(
                        [110.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.exit_fine_count).range(1..=100),
                    )
                    .changed();
                ui.add_space(SP3);
                form_label(ui, 72.0, "并发");
                changed |= ui
                    .add_sized(
                        [110.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.exit_concurrency).range(5..=200),
                    )
                    .changed();
                ui.add_space(SP4);
                ui.label(
                    RichText::new("SG/JP/KR 优先；HK 出口不建议用于 AI 登录类目标")
                        .size(13.5)
                        .color(WARN),
                );
            });
            ui.add_space(SP4);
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
                ui.add_space(SP3);
                if secondary_button(ui, "停止", self.scan_state == ScanState::Running).clicked() {
                    self.cancel_job();
                }
            });
            ui.add_space(SP4);
            let progress_text = match self.scan_state {
                ScanState::Idle => "进度：未开始".to_string(),
                ScanState::Running => format!("测评中 {:.0}%", self.progress * 100.0),
                ScanState::Cancelling => "正在停止…".to_string(),
            };
            progress_bar(ui, self.progress, &progress_text);
            ui.add_space(SP3);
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
        if !self.status_note.is_empty() {
            ui.add_space(SP2);
            ui.label(RichText::new(&self.status_note).size(14.0).color(ACCENT));
        }
        ui.add_space(SP5);
        section_title(ui, "出口排名");
        ui.add_space(SP3);
        if self.exit_showing_sample {
            sample_banner(
                ui,
                "尚无出口测评结果；点开始出口测评后显示真实排名（出口 IP/国家由 trace 回显实测）。",
            );
        } else if !self.exit_meta.is_empty() {
            ui.label(RichText::new(&self.exit_meta).size(13.5).color(TEXT_MUTED));
            ui.add_space(SP3);
        }
        self.exit_table(ui);
    }

    fn exit_table(&self, ui: &mut egui::Ui) {
        let targets = parse_targets(&self.settings.exit_targets);
        let shown_targets: Vec<String> = targets.iter().take(4).cloned().collect();
        // Columns: 出口 国家 出口IP TCP + targets + 评分 状态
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
        egui::Frame::new()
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
            });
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
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H + 4.0, rows.len(), |ui, range| {
                for i in range {
                    let row = &rows[i];
                    let fill = if i % 2 == 0 {
                        Color32::TRANSPARENT
                    } else {
                        ROW_ALT
                    };
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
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
                }
            });
    }

    fn page_combine(&mut self, ui: &mut egui::Ui) {
        panel(ui, |ui| {
            section_title(ui, "一键优化进度");
            ui.add_space(SP3);
            match &self.task {
                Some(task) if task.kind == TaskKind::Optimize => {
                    segmented_progress(ui, &task.phases, task.current);
                    ui.add_space(SP3);
                    progress_bar(
                        ui,
                        task.overall,
                        &format!(
                            "一键优化 {:.0}% · {}",
                            task.overall * 100.0,
                            task.eta_text()
                        ),
                    );
                }
                _ => {
                    segmented_progress(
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
                    );
                }
            }
            ui.add_space(SP4);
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
                ui.add_space(SP3);
                if secondary_button(ui, "用现有数据计算组合", idle).clicked() {
                    self.compute_combinations();
                }
                ui.add_space(SP3);
                if secondary_button(ui, "停止", self.scan_state == ScanState::Running).clicked() {
                    self.cancel_job();
                }
            });
        });
        ui.add_space(SP5);
        section_title(ui, "Top 5 组合推荐");
        ui.add_space(SP3);
        if self.combinations.is_empty() {
            sample_banner(
                ui,
                "尚无组合：先完成入口扫描与出口测评（出口需精测成功），或点一键全自动优化。",
            );
        } else if !self.combine_meta.is_empty() {
            ui.label(
                RichText::new(&self.combine_meta)
                    .size(13.5)
                    .color(TEXT_MUTED),
            );
            ui.add_space(SP3);
        }
        for (i, c) in self.combinations.iter().enumerate() {
            panel(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("组合 #{}", i + 1))
                            .font(heading_font(19.0))
                            .color(ACCENT),
                    );
                    ui.add_space(SP3);
                    ui.label(
                        RichText::new(format!(
                            "预估总延迟 {:.0}ms · 综合评分 {:.0}",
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
                        "入口 {}:{}（落地 {}，中位数 {:.0}ms） → 出口 {}（{}）",
                        c.entry_ip,
                        c.entry_port,
                        c.colo.as_deref().unwrap_or("未知"),
                        c.entry_median_ms,
                        c.exit_host,
                        c.exit_country.as_deref().unwrap_or("未知"),
                    ))
                    .size(FONT_BODY)
                    .color(TEXT),
                );
                ui.add_space(SP1);
                ui.label(RichText::new(&c.bottleneck).size(13.5).color(TEXT_MUTED));
            });
            ui.add_space(SP3);
        }
        if !self.status_note.is_empty() {
            ui.label(RichText::new(&self.status_note).size(14.0).color(ACCENT));
        }
    }

    fn page_config(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        panel(ui, |ui| {
            section_title(ui, "配置导出");
            ui.label(
                RichText::new("基于最近一次入口扫描的 Top 入口生成文本，只复制不自动改配置")
                    .size(FONT_SMALL)
                    .color(TEXT_MUTED),
            );
            ui.add_space(SP4);
            ui.horizontal(|ui| {
                form_label(ui, 96.0, "导出格式");
                let before = self.settings.export_format;
                egui::ComboBox::from_id_salt("export_format")
                    .selected_text(self.settings.export_format.label())
                    .width(220.0)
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
                form_label(ui, 72.0, "Top N");
                changed |= ui
                    .add_sized(
                        [92.0, CTRL_H],
                        egui::DragValue::new(&mut self.settings.export_top_n).range(1..=100),
                    )
                    .changed();
            });
            ui.add_space(SP3);
            match self.settings.export_format {
                ExportFormat::V2rayN | ExportFormat::Clash => {
                    ui.horizontal(|ui| {
                        form_label(ui, 96.0, "域名");
                        let r = ui.add_sized(
                            [240.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.export_domain)
                                .hint_text("你的节点域名（SNI/Host）")
                                .vertical_align(Align::Center),
                        );
                        changed |= r.lost_focus();
                        ui.add_space(SP3);
                        form_label(ui, 72.0, "路径");
                        let r = ui.add_sized(
                            [140.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.export_path)
                                .hint_text("/")
                                .vertical_align(Align::Center),
                        );
                        changed |= r.lost_focus();
                    });
                    ui.add_space(SP3);
                    ui.horizontal(|ui| {
                        form_label(ui, 96.0, "UUID");
                        ui.add_sized(
                            [380.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.export_uuid)
                                .password(true)
                                .hint_text("只在本机生成链接，不保存到数据库")
                                .vertical_align(Align::Center),
                        );
                    });
                }
                ExportFormat::Edgetunnel => {
                    ui.horizontal(|ui| {
                        form_label(ui, 96.0, "行模板");
                        let r = ui.add_sized(
                            [420.0, CTRL_H],
                            egui::TextEdit::singleline(&mut self.settings.export_template)
                                .hint_text(crate::export::DEFAULT_TEMPLATE)
                                .vertical_align(Align::Center),
                        );
                        changed |= r.lost_focus();
                    });
                    ui.add_space(SP2);
                    ui.label(
                        RichText::new("占位符 {ip} {port} {colo} {ms}；留空用默认模板，粘贴到面板自定义优选。")
                            .size(13.5)
                            .color(TEXT_MUTED),
                    );
                }
                ExportFormat::IpPort => {}
            }
            ui.add_space(SP4);
            let entries = self.export_entries();
            let generated = generate(self.settings.export_format, &entries, &self.export_params());
            ui.horizontal(|ui| {
                let can_copy = generated.is_ok();
                if primary_button(ui, "生成并复制配置", can_copy).clicked() {
                    if let Ok(text) = &generated {
                        ui.ctx().copy_text(text.clone());
                        self.store.log_export_async(
                            crate::runtime::utc_now_string(),
                            self.settings.export_format.key().to_string(),
                            format!("{} entries", entries.len()),
                        );
                        self.status_note = format!(
                            "已复制 {} 条{}配置，导出记录已写入 SQLite",
                            entries.len(),
                            self.settings.export_format.label()
                        );
                    }
                }
                ui.add_space(SP3);
                ui.label(
                    RichText::new(match &generated {
                        Ok(_) => format!("预览基于 {} 个实测入口", entries.len()),
                        Err(e) => e.clone(),
                    })
                    .size(13.5)
                    .color(if generated.is_ok() { TEXT_MUTED } else { WARN }),
                );
            });
            ui.add_space(SP4);
            ui.label(
                RichText::new("导出预览")
                    .size(FONT_BODY)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(SP2);
            let mut preview = generated.unwrap_or_else(|e| e);
            ui.add_sized(
                [ui.available_width(), 168.0],
                egui::TextEdit::multiline(&mut preview)
                    .interactive(false)
                    .font(egui::FontId::monospace(13.5)),
            );
        });
        ui.add_space(SP5);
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
                    });
                    ui.add_space(SP2);
                    ui.horizontal(|ui| {
                        if secondary_button(ui, "一键生成新配置", true).clicked() {
                            let entries = self.export_entries();
                            match generate(
                                self.settings.export_format,
                                &entries,
                                &self.export_params(),
                            ) {
                                Ok(text) => {
                                    ui.ctx().copy_text(text);
                                    self.store.log_export_async(
                                        crate::runtime::utc_now_string(),
                                        self.settings.export_format.key().to_string(),
                                        format!("{} entries (monitor)", entries.len()),
                                    );
                                    self.status_note =
                                        "新配置已复制到剪贴板，粘贴到面板/客户端生效".to_string();
                                }
                                Err(e) => self.status_note = e,
                            }
                        }
                        ui.add_space(SP3);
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
            ui.add_space(SP5);
        }
        panel(ui, |ui| {
            section_title(ui, "持续监控");
            ui.label(
                RichText::new("应用运行期间按间隔复测当前最优入口，劣化超阈值横幅提醒")
                    .size(FONT_SMALL)
                    .color(TEXT_MUTED),
            );
            ui.add_space(SP4);
            changed |= ui
                .checkbox(
                    &mut self.settings.monitor_enabled,
                    RichText::new("启用定时复测").size(FONT_BODY),
                )
                .changed();
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                form_label(ui, 160.0, "复测间隔（分钟）");
                changed |= ui
                    .add(
                        egui::Slider::new(&mut self.settings.monitor_interval_min, 5..=240)
                            .text("分钟"),
                    )
                    .changed();
            });
            ui.add_space(SP3);
            ui.horizontal(|ui| {
                form_label(ui, 160.0, "劣化阈值（%）");
                changed |= ui
                    .add(
                        egui::Slider::new(&mut self.settings.monitor_threshold_pct, 10..=200)
                            .text("%"),
                    )
                    .changed();
            });
            ui.add_space(SP4);
            ui.horizontal(|ui| {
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
                                "下次复测倒计时 {:02}:{:02}",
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
                    ui.add_space(SP4);
                    segmented_progress(ui, &task.phases, task.current);
                    ui.add_space(SP3);
                    progress_bar(
                        ui,
                        task.overall,
                        &format!(
                            "监控复测 {:.0}% · {}",
                            task.overall * 100.0,
                            task.eta_text()
                        ),
                    );
                }
            }
            ui.add_space(SP4);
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
            }
        });
        ui.add_space(SP5);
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
