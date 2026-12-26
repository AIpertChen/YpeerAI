# RouteForgeRs

A network route diagnostics and optimization tool that automatically finds
the best **entry × exit** combination for Cloudflare-based routes:
entry scanning, exit evaluation, combination recommendation, config
generation, and continuous monitoring.

It sells diagnostics and optimization — it does **not** sell nodes and does
not provide any proxy service.

> 线路优选器：自动寻找 Cloudflare「入口 × 出口」最优组合的诊断优化工具。
> 只做诊断优化，不卖节点、不提供代理服务。

## Status

GUI-first development. Current stage **G1** (entry scan wired): native GUI
(egui/eframe, no WebView), five pages (Dashboard / Entry Scan / Exit Test /
Combine / Config & Monitor), dark theme, SQLite-backed settings. Entry
scanning is real; remaining data areas show clearly labelled sample data
until their stage wires in:

| Stage | Scope |
|---|---|
| G0 | GUI shell + SQLite schema/settings |
| G0.1 | Visual polish, no-console Windows launch, app icon |
| G1 | Entry scan: IP ranges, TCP/TLS/download probes, colo detection (current) |
| G2 | Config export (edgetunnel / V2rayN / Clash text, copy to paste) |
| G3 | Exit evaluation: availability, target-site latency, reputation |
| G4 | Combination engine: top-5 entry × exit with bottleneck notes |
| G5 | Monitoring: scheduled re-tests, history trends, degradation alerts |
| G6 | Distribution (later) |

## Deliverable shape

Exactly two files: one portable `routeforgers.exe` plus a
`routeforgers.db` (SQLite) created next to it on first run. No installer,
no config files (settings live in the database), no bundled fonts (a system
CJK font is loaded at runtime; set `ROUTEFORGERS_FONT` to override).
The app icon is generated from code (`src/icon.rs`): build.rs embeds the
multi-size ICO into the Windows PE and the GUI renders the same artwork for
the window/taskbar icon, so the repository contains text files only.

## Run / build

```sh
cargo run --release              # GUI; db in working dir during development
cargo run -- --db /path/to/routeforgers.db --page entry
cargo run -- --scan-entry 2000 --network "home"   # headless scan + verdict
cargo test
cargo fmt --check && cargo clippy --all-targets
```

Windows cross-compile (from Linux):

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu   # needs mingw-w64 linker
```

## Threading model

Built to stay at 60 fps while scanning:

- GUI main thread only renders; it never does network/disk/DB blocking work.
- A tokio multi-thread runtime (workers = CPU cores) runs all probes,
  bounded by a semaphore (default concurrency 200, persisted in settings).
- Each probe has its own timeout and error isolation (`JoinSet`); one
  failure never aborts the batch.
- Results stream to the GUI over a bounded channel (backpressure) and are
  drained in ~100 ms batches; progress repaints are throttled.
- SQLite is owned by a dedicated DB actor thread; batch writes run in one
  transaction, settings saves are fire-and-forget.
- Cancellation via `CancellationToken`: the stop button responds instantly.
- Large tables render virtualized (`show_rows`, visible rows only);
  chart series are decimated before drawing.

## Data

All runtime and result data lives in SQLite (`runs`, `entry_results`,
`probe_samples`, `sources_cache`, `settings`, `exports_log`), WAL mode,
schema migrated via `user_version`. Back up by copying the one `.db` file.

## Scanning behaviour

Entry scanning connects to candidate Cloudflare IPs to measure TCP
connect latency, TLS handshake time, and download throughput, with bounded,
configurable concurrency and short timeouts. Two stages: a TCP coarse screen
(3 samples per candidate: median / p95 / jitter) over candidates sampled
across all official Cloudflare IPv4 ranges (fetched live, cached in SQLite,
built-in snapshot as last resort), then TLS handshake + `/cdn-cgi/trace`
colo detection + a bounded download test on the fastest entries.
**Acceptance line: best true-connect median ≤ 130 ms** on your own network;
p95 / jitter / throughput are recorded for stability, not gated. It is a diagnostics tool in
the spirit of ping/traceroute: it only measures, generates config text for
the user to paste, and never modifies client/panel configuration itself.
Keep concurrency reasonable on your own network.

## License

MIT
