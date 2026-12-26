//! egui GUI: five pages, commercial-grade dark theme, SQLite settings.
//!
//! Design system (G0.1): every page is built only from the tokens below —
//! spacing scale, five-tier type scale, radii, and color tokens — so
//! alignment and rhythm stay identical across pages and window sizes.
//! Sample data is always labelled; feature stages wire in real data.

use crate::engine::decimate;
use crate::export::ExportFormat;
use crate::fonts::heading_font;
use crate::probe::{EntryMeasurement, EntryScanParams};
use crate::runtime::{JobEvent, JobHandle, ScanSummary, WorkerRuntime};
use crate::store::{DbHandle, LatestRun};
use egui::{Align, Color32, Layout, RichText};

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
            Page::Dashboard => "G4 接通最优组合",
            Page::EntryScan => "真实扫描已接通",
            Page::ExitTest => "G3 接通出口测评",
            Page::Combine => "G4 接通组合引擎",
            Page::ConfigMonitor => "G2 导出 / G5 监控",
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
}

impl RouteForgeApp {
    pub fn new(store: DbHandle, start_page: Page) -> Self {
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
        }
    }

    /// Drain background job events in one batch per frame; while a job runs,
    /// repaint at ~10 fps for progress instead of per-result.
    fn poll_job_events(&mut self, ctx: &egui::Context) {
        if self.scan_state == ScanState::Idle {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let Some(job) = &self.job else { return };
        let mut dirty = false;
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
                }
                Ok(JobEvent::EntryMeasured(m)) => {
                    // Upsert: coarse result first, fine update replaces it.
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
                Ok(JobEvent::Finished(summary)) => {
                    let verdict = match summary.best_median_ms {
                        Some(ms) if ms <= 130.0 => {
                            format!("最优中位数 {ms:.0}ms ≤ 130ms，达标 ✓")
                        }
                        Some(ms) => format!("最优中位数 {ms:.0}ms > 130ms，未达标"),
                        None => "无可用入口".to_string(),
                    };
                    self.status_note =
                        format!(
                        "{}扫描完成：候选 {}，可用 {}，精测 {}，耗时 {:.1}s。{}（p95 {}，只记录）",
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
                    // Reflect the finished run in the status bar immediately.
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
                    self.last_summary = Some(*summary);
                    self.scan_state = ScanState::Idle;
                    self.job = None;
                    self.progress = 1.0;
                    dirty = true;
                    break;
                }
                Ok(JobEvent::Failed(msg)) => {
                    self.status_note = format!("扫描失败：{msg}");
                    self.scan_state = ScanState::Idle;
                    self.job = None;
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.scan_state = ScanState::Idle;
                    self.job = None;
                    break;
                }
            }
        }
        if dirty {
            // One sort per drained batch, never per result: stays 60fps.
            self.entry_rows.sort_by(|a, b| {
                b.score
                    .unwrap_or(f64::MIN)
                    .partial_cmp(&a.score.unwrap_or(f64::MIN))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
    }

    fn start_entry_scan(&mut self) {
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
            .exact_height(56.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SOFT)),
            )
            .show(ctx, |ui| {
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
        if self.showing_sample {
            sample_banner(
                ui,
                "以下卡片为版式示例，入口扫描后显示真实最优入口；组合在 G4 接通。",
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
        ui.columns(4, |cols| {
            match &best_card {
                Some((value, sub)) => {
                    stat_card(&mut cols[0], "最优入口（实测）", value, sub, ACCENT)
                }
                None => stat_card(
                    &mut cols[0],
                    "最优入口（示例）",
                    "— —",
                    "入口扫描后显示",
                    ACCENT,
                ),
            }
            stat_card(
                &mut cols[1],
                "最优出口（示例）",
                "— —",
                "G3 测评后显示",
                ACCENT2,
            );
            stat_card(
                &mut cols[2],
                "组合总延迟（示例）",
                "暂无",
                "G4 组合引擎计算",
                ACCENT,
            );
            stat_card(
                &mut cols[3],
                "综合评分（示例）",
                "暂无",
                "入口 × 出口加权",
                ACCENT2,
            );
        });
        ui.add_space(SP5);
        primary_button(ui, "一键全自动优化（G4 接通）", false);
        ui.add_space(SP5);
        section_title(ui, "延迟趋势");
        ui.add_space(SP3);
        sample_banner(ui, "趋势图占位，G5 起读取 SQLite 历史记录绘制。");
        panel(ui, |ui| {
            let width = ui.available_width();
            let (rect, _resp) =
                ui.allocate_exact_size(egui::vec2(width, 210.0), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            // Faint horizontal gridlines for a chart feel.
            for i in 1..4 {
                let y = rect.top() + rect.height() * i as f32 / 4.0;
                painter.line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                    egui::Stroke::new(1.0_f32, BORDER_SOFT),
                );
            }
            let sample: [(f32, f32); 8] = [
                (0.04, 0.30),
                (0.17, 0.44),
                (0.30, 0.38),
                (0.43, 0.58),
                (0.56, 0.52),
                (0.69, 0.68),
                (0.82, 0.63),
                (0.96, 0.76),
            ];
            let pts: Vec<egui::Pos2> = decimate(&sample, 120)
                .iter()
                .map(|(x, y)| {
                    egui::pos2(
                        rect.left() + x * rect.width(),
                        rect.top() + y * rect.height(),
                    )
                })
                .collect();
            for w in pts.windows(2) {
                painter.line_segment([w[0], w[1]], egui::Stroke::new(2.5_f32, WARN));
            }
            for p in &pts {
                painter.circle_filled(*p, 4.0, WARN);
                painter.circle_filled(*p, 1.8, Color32::WHITE);
            }
            painter.text(
                rect.left_top() + egui::vec2(SP3, SP2),
                egui::Align2::LEFT_TOP,
                "示例趋势（非真实数据）",
                egui::FontId::proportional(13.5),
                WARN,
            );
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
                    if let Some(job) = &self.job {
                        job.cancel.cancel();
                    }
                    self.scan_state = ScanState::Cancelling;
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
        sample_banner(ui, "出口测评在 G3 接通；下表为版式示例，不是真实测量结果。");
        panel(ui, |ui| {
            let spec: [(&str, f32, Align); 8] = [
                ("出口", 150.0, Align::Min),
                ("国家", 72.0, Align::Center),
                ("信誉分", 104.0, Align::Center),
                ("claude.ai", 124.0, Align::Max),
                ("chatgpt.com", 140.0, Align::Max),
                ("google.com", 124.0, Align::Max),
                ("youtube.com", 132.0, Align::Max),
                ("状态", 80.0, Align::Center),
            ];
            let base_total: f32 = spec.iter().map(|c| c.1).sum();
            let scale = ((ui.available_width()) / base_total).clamp(0.72, 1.12);
            let widths: Vec<f32> = spec.iter().map(|c| c.1 * scale).collect();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for ((h, _, align), w) in spec.iter().zip(widths.iter()) {
                    cell(ui, *w, *align, h, ACCENT, 14.0, true);
                }
            });
            ui.separator();
            let rows = [
                [
                    "示例出口 A",
                    "SG",
                    "示例 76",
                    "示例 120ms",
                    "示例 135ms",
                    "示例 60ms",
                    "示例 90ms",
                    "待测",
                ],
                [
                    "示例出口 B",
                    "JP",
                    "示例 72",
                    "示例 150ms",
                    "示例 142ms",
                    "示例 85ms",
                    "示例 110ms",
                    "待测",
                ],
                [
                    "示例出口 C",
                    "KR",
                    "示例 70",
                    "示例 165ms",
                    "示例 158ms",
                    "示例 95ms",
                    "示例 125ms",
                    "待测",
                ],
            ];
            for (i, row) in rows.iter().enumerate() {
                let fill = if i % 2 == 0 {
                    Color32::TRANSPARENT
                } else {
                    ROW_ALT
                };
                egui::Frame::new()
                    .fill(fill)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(0, 2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            for ((_, _, align), (text, w)) in
                                spec.iter().zip(row.iter().zip(widths.iter()))
                            {
                                cell(ui, *w, *align, text, TEXT, FONT_TABLE, false);
                            }
                        });
                    });
            }
        });
        ui.add_space(SP5);
        primary_button(ui, "开始出口测评（G3 接通）", false);
        ui.add_space(SP3);
        ui.label(
            RichText::new("出口源可插拔并缓存到 SQLite；信誉分只作参考，不承诺出身。")
                .size(13.5)
                .color(TEXT_MUTED),
        );
    }

    fn page_combine(&mut self, ui: &mut egui::Ui) {
        sample_banner(ui, "组合推荐在 G4 接通；以下卡片为版式示例，不是真实推荐。");
        for i in 1..=3 {
            panel(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("示例组合 #{i}"))
                            .font(heading_font(19.0))
                            .color(ACCENT),
                    );
                    ui.add_space(SP2);
                    ui.label(
                        RichText::new("示例数据")
                            .size(FONT_SMALL)
                            .strong()
                            .color(WARN),
                    );
                });
                ui.add_space(SP2);
                ui.label(
                    RichText::new(
                        "入口（示例）— —    出口（示例）— —    总延迟（示例）暂无    评分（示例）暂无",
                    )
                    .size(FONT_BODY)
                    .color(TEXT),
                );
                ui.add_space(SP1);
                ui.label(
                    RichText::new(
                        "短板说明（示例）：接通后这里写清哪一段慢、慢多少、为什么推荐这个组合。",
                    )
                    .size(13.5)
                    .color(TEXT_MUTED),
                );
            });
            ui.add_space(SP3);
        }
        ui.add_space(SP2);
        primary_button(ui, "计算最优组合（G4 接通）", false);
    }

    fn page_config(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        panel(ui, |ui| {
            section_title(ui, "配置导出");
            ui.add_space(SP4);
            ui.horizontal(|ui| {
                form_label(ui, 96.0, "导出格式");
                let before = self.settings.export_format;
                egui::ComboBox::from_id_salt("export_format")
                    .selected_text(self.settings.export_format.label())
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for f in [
                            ExportFormat::Edgetunnel,
                            ExportFormat::V2rayN,
                            ExportFormat::Clash,
                        ] {
                            ui.selectable_value(&mut self.settings.export_format, f, f.label());
                        }
                    });
                if self.settings.export_format != before {
                    changed = true;
                }
                ui.add_space(SP3);
                primary_button(ui, "生成并复制配置（G2 接通）", false);
            });
            ui.add_space(SP3);
            ui.label(
                RichText::new(
                    "只生成文本供粘贴，不自动修改任何客户端/面板配置；导出记录写入 SQLite。",
                )
                .size(13.5)
                .color(TEXT_MUTED),
            );
            ui.add_space(SP4);
            ui.label(
                RichText::new("导出预览")
                    .size(FONT_BODY)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(SP2);
            sample_banner(ui, "预览为格式示例，不是真实节点配置。");
            ui.add_sized(
                [560.0, 44.0],
                egui::TextEdit::multiline(&mut "172.64.x.x:443#RF-NRT-38ms（示例）".to_string())
                    .interactive(false)
                    .vertical_align(Align::Center),
            );
        });
        ui.add_space(SP5);
        panel(ui, |ui| {
            section_title(ui, "持续监控");
            ui.label(
                RichText::new("设置已可保存，G5 接通执行")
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
            ui.label(
                RichText::new("线路劣化时提醒并生成新配置（G5）；历史趋势查 SQLite。")
                    .size(13.5)
                    .color(TEXT_MUTED),
            );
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
