//! RouteForgeRs — entry x exit route optimizer (GUI-first build).
//!
//! Windows: GUI subsystem, so double-clicking the exe opens the GUI
//! directly with no console window. Trade-off: --help/--version print
//! nowhere on Windows (GUI-first tool); --db/--page still take effect.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//!
//! Usage: RouteForgeRs [--db <path>] [--page dashboard|entry|exit|combine|config] [--size WxH]\n       RouteForgeRs --scan-entry [count] [--network <label>] [--db <path>]  (headless scan)

mod app;
mod engine;
#[allow(dead_code)] // export wiring lands in G2
mod export;
mod fonts;
#[allow(dead_code)] // ico_bytes/png_bytes are used by build.rs via the same file
mod icon;
mod probe;
mod probe_e2e;
mod probe_exit;
mod runtime;
mod store;

use std::path::PathBuf;

struct Args {
    db: PathBuf,
    page: app::Page,
    size: [f32; 2],
    /// Headless entry scan: Some(candidate_count) runs without GUI.
    scan_entry: Option<usize>,
    /// Start a job on launch (entry|exit|optimize): automation/screenshots.
    autostart: Option<String>,
    network_label: String,
}

fn parse_args() -> Args {
    let mut db: Option<PathBuf> = None;
    let mut page = app::Page::Dashboard;
    let mut size = [1280.0f32, 800.0f32];
    let mut scan_entry: Option<usize> = None;
    let mut autostart: Option<String> = None;
    let mut network_label = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => {
                if let Some(v) = args.next() {
                    db = Some(PathBuf::from(v));
                }
            }
            "--page" => {
                if let Some(v) = args.next() {
                    page = app::Page::from_key(&v);
                }
            }
            "--size" => {
                if let Some(v) = args.next() {
                    if let Some((w, h)) = v.split_once('x') {
                        if let (Ok(w), Ok(h)) = (w.parse::<f32>(), h.parse::<f32>()) {
                            size = [w, h];
                        }
                    }
                }
            }
            "--scan-entry" => {
                scan_entry = Some(args.next().and_then(|v| v.parse().ok()).unwrap_or(2000));
            }
            "--autostart" => {
                autostart = args.next();
            }
            "--network" => {
                if let Some(v) = args.next() {
                    network_label = v;
                }
            }
            "--help" | "-h" => {
                println!(
                    "RouteForgeRs {}\n\nUsage: RouteForgeRs [--db <path>] [--page dashboard|entry|exit|combine|config] [--size WxH]\n       RouteForgeRs --scan-entry [count] [--network <label>] [--db <path>]  (headless scan)\n\nData file: routeforgers.db next to the executable (created on first run).",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            "--version" | "-V" => {
                println!("RouteForgeRs {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                eprintln!("[routeforgers] unknown argument: {other} (try --help)");
            }
        }
    }
    Args {
        db: db.unwrap_or_else(store::default_db_path),
        page,
        size,
        scan_entry,
        autostart,
        network_label,
    }
}

fn main() -> eframe::Result<()> {
    let args = parse_args();
    let (db_path, start_page, window_size, autostart) = (
        args.db.clone(),
        args.page,
        args.size,
        args.autostart.clone(),
    );
    let store = store::DbHandle::open(&db_path).unwrap_or_else(|e| {
        eprintln!(
            "[routeforgers] cannot open database {}: {e}",
            db_path.display()
        );
        std::process::exit(1);
    });
    eprintln!("[routeforgers] database: {}", store.path.display());

    if let Some(count) = args.scan_entry {
        std::process::exit(headless_scan(store, count, args.network_label));
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RouteForgeRs 线路优选器")
            .with_icon(window_icon())
            .with_inner_size(window_size)
            .with_min_inner_size([980.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RouteForgeRs",
        options,
        Box::new(move |cc| {
            fonts::install_cjk_font(&cc.egui_ctx);
            app::apply_theme(&cc.egui_ctx);
            Ok(Box::new(app::RouteForgeApp::new(
                store, start_page, autostart,
            )))
        }),
    )
}

/// Window/taskbar icon: generated from code (`src/icon.rs`), same artwork
/// build.rs embeds into the Windows PE. No binary icon assets in the repo.
fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: icon::render_rgba(64),
        width: 64,
        height: 64,
    }
}

/// Headless entry scan (diagnostics / automation): prints progress and the
/// acceptance verdict. Acceptance gates (v0.6.3): median <= 130 ms AND
/// p95 < 300 ms, both hard. Note the Windows build is GUI-subsystem, so this
/// output is visible on Linux/macOS terminals.
fn headless_scan(store: store::DbHandle, count: usize, network_label: String) -> i32 {
    let runtime = match runtime::WorkerRuntime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[routeforgers] worker runtime failed: {e}");
            return 1;
        }
    };
    let params = probe::EntryScanParams {
        candidate_count: count,
        ..Default::default()
    };
    let mut last_pct = -1i32;
    let result =
        runtime.run_entry_scan_blocking(params, store, network_label, |event| match event {
            runtime::JobEvent::Note(note) => println!("{note}"),
            runtime::JobEvent::Progress { done, total } => {
                let pct = if *total > 0 {
                    (done * 100 / total) as i32
                } else {
                    0
                };
                if pct >= last_pct + 10 {
                    last_pct = pct;
                    println!("进度 {pct}%");
                }
            }
            _ => {}
        });
    match result {
        Ok(s) => {
            println!(
                "完成：候选 {}，可用 {}，失败 {}，精测 {}，耗时 {:.1}s",
                s.total,
                s.ok,
                s.failed,
                s.fine_done,
                s.elapsed_ms as f64 / 1000.0
            );
            println!("{}", s.source_note);
            match (s.best_median_ms, &s.best_ip) {
                (Some(ms), Some(ip)) => {
                    println!(
                        "最优入口 {ip} 落地 {}：真连接中位数 {ms:.1}ms，p95 {}",
                        s.best_colo.as_deref().unwrap_or("未知"),
                        s.best_p95_ms
                            .map(|v| format!("{v:.1}ms"))
                            .unwrap_or_else(|| "暂无".to_string())
                    );
                    if engine::acceptance_pass(ms, s.best_p95_ms) {
                        println!(
                            "验收：中位数 {ms:.1}ms ≤130 且 p95 <300，双达标（以本机网络为准）"
                        );
                    } else {
                        println!("验收：未达标（须中位数≤130 且 p95<300，以本机网络为准）");
                    }
                }
                _ => println!("验收：无可用入口"),
            }
            0
        }
        Err(e) => {
            eprintln!("[routeforgers] scan failed: {e}");
            1
        }
    }
}
