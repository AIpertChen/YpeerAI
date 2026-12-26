# Changelog

## Unreleased — icon codegen

- App icon is now generated from code (`src/icon.rs`, analytic rendering
  with supersampling) instead of binary assets: build.rs generates the
  multi-size ICO and embeds it into the Windows PE, the GUI renders the
  same artwork for the window/taskbar icon. Repository is text-only;
  `image` dependency dropped

## 0.2.0 — G1 entry scan

- Real two-stage entry scan: official Cloudflare IPv4 ranges fetched live
  (cached in `sources_cache`, built-in snapshot fallback, source shown in UI),
  reproducible candidate sampling across all ranges
- Coarse stage: 3-sample TCP connect timing (median / p95 / jitter),
  semaphore-limited concurrency (default 200), per-probe timeouts and
  classified errors, streaming results into the virtualized table
- Fine stage on the fastest entries (default top 100, concurrency capped
  at 32): rustls TLS handshake timing with configurable test host,
  `/cdn-cgi/trace` colo detection, bounded download-speed test
  (1 MB cap, 5 s cap) — partial failures keep whatever succeeded
- Results ranked by score and batch-written to SQLite
  (`runs` / `entry_results` / `probe_samples`); stop button cancels
  instantly and partial results are still saved; latest scan restored
  on startup; status bar baseline/last-scan from real data
- Acceptance verdict in UI and headless mode: best true-connect median
  ≤ 130 ms (p95 recorded only)
- Headless mode: `--scan-entry [count] [--network <label>]`

## 0.1.1 — G0.1 polish + icon

- Windows GUI subsystem: double-click opens the GUI directly, no console window
- Commercial visual pass: design tokens (spacing/type/radius/color), custom
  navigation, aligned cards/forms/tables, deep blue-violet theme with
  cyan/violet neon accents, bold heading font (system font, runtime-loaded)
- App icon (neon route motif): multi-size ICO embedded into the Windows PE
  resource section by build.rs (no external resource compiler needed),
  same artwork as the window/taskbar icon (generated from code, see
  Unreleased above)

## 0.1.0 — G0 GUI shell

- egui/eframe native GUI, dark theme, five pages with navigation and status bar
- Runtime system CJK font loading (no bundled font, single-exe friendly)
- SQLite storage (rusqlite bundled, WAL, `user_version` migrations):
  runs / entry_results / probe_samples / sources_cache / settings / exports_log
- Settings persisted in SQLite (scan params, monitor, export format, network label)
- Sample data clearly labelled; feature buttons marked with their stage (G1–G5)
- Scoring helpers (median / p95 / entry score) and edgetunnel export format with tests
