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

GUI-first development. Current stage **G5 + v0.7.2** (entry + export + exit + combination + monitoring + end-to-end true-connection probe wired; feature-complete): native GUI
(egui/eframe, no WebView), five pages (Dashboard / Entry Scan / Exit Test /
Combine / Config & Monitor), dark theme, SQLite-backed settings. Entry
scanning is real; remaining data areas show clearly labelled sample data
until their stage wires in:

| Stage | Scope |
|---|---|
| G0 | GUI shell + SQLite schema/settings |
| G0.1 | Visual polish, no-console Windows launch, app icon |
| G1 | Entry scan: IP ranges, TCP/TLS/download probes, colo detection |
| G2 | Config export (edgetunnel / V2rayN / Clash / IP:port text, copy to paste) |
| G3 | Exit evaluation: ProxyIP sources, target-site latency matrix, egress ID |
| G4 | Combination engine: top-5 entry × exit with bottleneck notes |
| G5 | Monitoring: scheduled re-tests, history trends, degradation alerts (current) |
| G6 | Distribution (later) |

## Deliverable shape

Exactly two files: one portable executable, delivered with a
versioned file name (`RouteForgeRs-vX.Y.Z.exe`, e.g.
`RouteForgeRs-v0.7.2.exe`, so new and old builds can sit side by side
without overwriting each other), plus a `routeforgers.db` (SQLite)
created next to it on first run and shared by every version in the
same directory. No installer,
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

### Pre-delivery mock testbed (交付前跑模拟台)

Before delivering any build, run the local mock testbed — simulated
edge fault modes on 127.0.0.1 (healthy entry, websocket forcibly
closed, WS HTTP error, trace without colo, trace HTTP 500, slow
responses, TLS hang/timeout, TLS garbage/reset, TCP refused)
exercised through the production fine-probe path, asserting
verification, WS handshake, failure classification, scoring and
export-group selection:

```sh
cargo test probe::testbed   # offline, short injected timeouts, no flake
cargo test                  # full suite must be green before delivery
```

The end-to-end probe has its own local mock WS+VLESS server in
`src/probe_e2e.rs` tests (full handshake + timing, `/proxyip=` path
capture, wrong UUID, WS reject, target timeout), run by the full
suite. The testbed proves the code reacts correctly to each fault shape;
it is **not** a real-link measurement and does not replace field
acceptance on the user's own network (median <=130ms, p95 <300ms,
exported node actually connecting).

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

## Config export (G2)

From the latest entry scan's top entries, the Config page generates four
paste-ready formats: edgetunnel custom-preferred lines
(`IP:port#remark`, one per line, editable template with
`{ip} {port} {colo} {ms}` placeholders — format verified against the
edgetunnel docs), V2rayN `vless://` links and a Clash/mihomo YAML
fragment (entry IP as address, your domain as SNI/Host, WS+TLS), and a
plain `IP:port` list. The UUID is persisted in the local SQLite
settings (restored on restart, clearable from the export page); it
stays in the local database only — never uploaded, and the db is
gitignored / excluded from repository sync. Export events are logged
to `exports_log` (count only, no credentials). The tool only copies text — it never edits panel/client
configuration itself.

## Exit evaluation (G3) and global progress

ProxyIP candidates come from an editable source list plus optional
remote https source URLs (cached in `sources_cache`). A ProxyIP forwards
TLS by SNI to Cloudflare-hosted sites, so the probe connects to the
ProxyIP with SNI = target host to probe the user -> ProxyIP -> target
path, and reads egress IP/country from `/cdn-cgi/trace` (`ip=`/`loc=`)
through the same endpoint. Local evaluation only verifies
reachability, target availability and egress country: locally
measured latency is user -> ProxyIP, not the Worker -> ProxyIP leg
of the real route, so it never enters exit scoring magnitudes or
combination estimates (v0.6.8). Non-Cloudflare targets may fail through a
ProxyIP and are recorded as such. Default candidates are the
community-documented regional ProxyIP domains
(`proxyip.{sg,jp,kr,hk,us,de}.cmliussss.net`); their reachability was
not verifiable from the build machine (intercepted egress), so the UI
labels them unverified and the first local run is the verification.
SG/JP/KR score a preference bonus; HK is penalized and flagged as not
recommended for AI login-class targets; CN egress is heavily
penalized (it defeats the route's purpose).

Every background job (entry/exit/optimize/monitor/end-to-end) drives a global
progress system: the top bar always shows task name, current phase,
percentage, counts, elapsed/ETA and a cancel button on every page;
entry/exit pages add segmented coarse/fine bars, the combine page a
three-segment optimize bar, and the dashboard a task-status card.

## Combination (G4)

Top entries x top exits are ranked into Top-5 combinations (at most two
per exit host for diversity). Ranking is driven by the measured entry
(median/p95/verified/WS); exits contribute suitability only
(reachable, target success rate, egress country). The displayed
estimate is `entry_median + region-distance tier` (entry colo region
-> exit region, coarse geography buckets), labelled as an estimate,
not a measurement; true end-to-end latency is whatever the imported
node measures. Acceptance still uses the measured entry dual gates
(median <= 130 ms AND p95 < 300 ms). One-click optimize chains entry scan -> exit
evaluation -> combination with a three-segment progress bar, and the
dashboard cards show the real best entry/exit/combination.

## End-to-end true-connection probe (v0.7.2)

On the Combine page the tool acts as the client and measures the
full route per combination: TCP -> TLS (SNI/Host = your node
domain) -> WebSocket upgrade -> VLESS handshake (UUID from the
local settings) -> inner TLS to a target site (default
`www.google.com:443`), cold-start TTFB plus steady-state HEAD round trips (ranking metric) and per-stage
medians. Staged elimination: up to 12 candidate entries are
screened against the baseline exit (2 samples), then the top 5
entries run the matrix against every reachable ProxyIP from the
exit evaluation (CN excluded, cap 8) at a configurable sample
count (default 3) and concurrency (default 16), with
cancellation and streamed, ranked results persisted to
`e2e_results` (schema v8).

Pinned exits use the edgetunnel WS path form
`/proxyip=<host:port>` (per official docs this overrides the
PROXYIP environment variable); whether a given deployment
version supports it is decided by the field measurement, and
the UI labels it as such. The baseline combination — no ProxyIP
specified, path `/`, labelled "Worker直连基线（不指定ProxyIP）"
— ranks in the same table and metric as pinned ProxyIPs, so
whether direct is faster is answered by measurement. The
baseline follows the Worker backend configuration: direct
Worker egress when no backend PROXYIP is set, the backend exit
when one is. "用此组合导出" preselects the entry and pins the
same path into the generated V2rayN link (baseline exports `/`).
The dashboard best-combination card prefers measured
end-to-end results and shows the baseline-vs-ProxyIP verdict;
the region-distance estimate remains only as fallback.

## Monitoring & history (G5)

While the app runs, scheduled re-tests (configurable interval and
degradation threshold, persisted) re-probe the current top entries;
results land in `monitor_log`, degradation beyond the threshold (and
above the 130 ms line) raises a banner with one-click new-config copy
or full re-optimize. The dashboard trend chart reads real SQLite
history (entry best-median or combination estimate series), and the
config page shows the next re-test countdown plus the monitor log.

## Data

All runtime and result data lives in SQLite (`runs`, `entry_results`,
`probe_samples`, `exit_results`, `target_latencies`, `combinations`,
`e2e_results`, `monitor_log`, `sources_cache`, `settings`,
`exports_log`), WAL mode,
schema migrated via `user_version`. Back up by copying the one `.db` file.

## Scanning behaviour

Entry scanning connects to candidate Cloudflare IPs to measure TCP
connect latency, TLS handshake time, and download throughput, with bounded,
configurable concurrency and short timeouts. Two stages: a TCP coarse screen
(3 samples per candidate: median / p95 / jitter) over candidates sampled
across all official Cloudflare IPv4 ranges (fetched live, cached in SQLite,
built-in snapshot as last resort), then TLS handshake + `/cdn-cgi/trace`
colo detection + a bounded download test on the fastest entries.
**Acceptance gates: true-connect median ≤ 130 ms AND p95 < 300 ms**
(both hard gates since v0.6.3) on your own network; jitter / throughput
are recorded for stability. It is a diagnostics tool in
the spirit of ping/traceroute: it only measures, generates config text for
the user to paste, and never modifies client/panel configuration itself.
Keep concurrency reasonable on your own network.

## License

MIT
