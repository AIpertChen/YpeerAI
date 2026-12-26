# Changelog

## 0.7.2 — e2e probe contention + metric fixes (field fix)

Field matrix still read ~628ms steady vs 216ms single-node, with
mass inner-tls/ws timeouts at concurrency 16.

- E2E concurrency default 16 -> 4 (legacy stored 16 capped once,
  UI adjustable 1..=16); screening and matrix limited separately
  (screen <=4, matrix half, <=4).
- Steady-state HEAD now targets /generate_204 on gstatic/google
  (same endpoint V2rayN/Xray real delay uses) instead of HEAD /
  on www.google.com; one uncounted warm-up round per tunnel.
- Explicit flush after WS upgrade, VLESS frame, pump frames and
  HEAD writes; frame reader no longer pops byte-by-byte.
  (TCP_NODELAY was already set; steady rounds already reused the
  inner TLS connection — verified in code, now also by a mock
  delay-injection test: 50ms injected, median must land 45-90ms.)
- Ranking penalizes low success rate (2/3 x1.25, 1/3 x1.5);
  timeout samples never enter medians; partial-failure rows show
  HTTP status plus the error and the penalty label.
- Delivered as `RouteForgeRs-v0.7.2.exe` plus `.zip`.

## 0.7.1 — steady-state e2e metric + candidate tiering (field fix)

- Root cause 1 (metric): every v0.7.0 sample rebuilt TCP+TLS+WS+
  VLESS+inner TLS from scratch, so "TTFB median" was cold-start
  setup + first byte (field: best 1590ms, baseline 2060ms) while
  the same line showed 216ms in V2rayN. Cold TTFB is now kept
  and labelled only; ranking, dual-gate verdicts, dashboard and
  the direct-vs-ProxyIP conclusion use steady-state latency:
  repeated HEAD round trips inside the established tunnel
  (5 per connection), median/p95, same magnitude as a client's
  current-delay readout. Schema v9 stores both metrics
- Root cause 2 (candidates): screening pool was taken in raw
  score order (score mixes download/TLS) and matrix slots were
  decided by cold TTFB, so 190ms LAX entries filled the matrix
  and the 49ms HKG verified+dual entry never advanced.
  Candidates now sort by qualification tier (verified+dual+WS
  first), then entry median/p95; connected tier-0 entries are
  guaranteed matrix slots, remaining slots fill by steady-state
- Regression tests: dual HKG beats higher-scored slow LAX in
  candidate selection; mock WS+VLESS server answers repeated
  HEADs and steady samples aggregate per connection; ranking
  ignores cold TTFB magnitude
- Delivered as `RouteForgeRs-v0.7.1.exe` plus a `.zip` (exe
  downloads were blocked for the user; zip worked)

## 0.7.0 — end-to-end true-connection probe (entry x exit matrix)

- The tool now acts as the client and measures the full route per
  combination: TCP -> TLS (SNI/Host = your node domain) ->
  WebSocket upgrade -> VLESS handshake (UUID from local settings)
  -> inner TLS to the target site, timing first byte (TTFB) plus
  per-stage medians. Multiple samples per combination, median/p95
  ranking, bounded concurrency (default 16, configurable),
  cancellation, streamed results, persisted to the new SQLite
  `e2e_results` table (schema v8)
- Staged elimination: candidate entries are screened against the
  baseline exit, then the top 5 entries run the full matrix
  against every reachable ProxyIP (CN excluded, cap 8)
- The baseline combination — no ProxyIP specified, WS path `/`,
  labelled "Worker直连基线（不指定ProxyIP）" — is a first-class
  row in the same ranking and metric as pinned ProxyIPs, so
  whether direct is faster is answered by measurement. Note the
  baseline follows the Worker backend configuration: direct
  Worker egress when no backend PROXYIP is set, the backend exit
  when one is
- Pinned exits use the edgetunnel WS path form
  `/proxyip=<host:port>` (per official docs, overrides the
  PROXYIP environment variable); whether a given deployment
  version supports it is decided by the field measurement, and
  the UI says so. Exporting a measured combination pins the same
  path into the generated V2rayN link (baseline exports `/`)
- Dashboard best-combination and baseline-vs-ProxyIP cards now
  prefer measured end-to-end results over the region-distance
  estimate; the estimate remains as fallback
- Mock testbed extended with a local WS+VLESS server: full
  handshake + timing + `/proxyip=` path capture, wrong-UUID,
  WS-reject (403) and target-timeout classification. Fake UUID
  and example domains only; simulation is not a real-link result
- Delivered as `RouteForgeRs-v0.7.0.exe`, coexisting with older
  versioned builds and sharing the same `routeforgers.db`

## 0.6.8 — exit model correction (field finding)

- Root cause: the combination estimate added locally measured
  ProxyIP latency, but the real route is
  user -> CF entry -> Worker -> ProxyIP -> target. Local probes
  measure user -> ProxyIP and mix in the user's broadband path;
  they say nothing about the Worker -> ProxyIP leg. Field case:
  local exit leg 1003ms, combined estimate 1053ms, yet the
  imported node ran 216ms end-to-end
- Combinations now rank primarily by measured entry
  (median/p95/verified/WS). Exits contribute suitability only:
  reachable, target-site success rate, egress country
  (SG/JP/KR preferred, HK caution, CN heavily penalized — a CN
  egress defeats the route's purpose). Local latency magnitudes
  never enter exit score or combination ranking, including stale
  stored scores (recomputed on restore)
- The displayed estimate is entry median + a coarse geography
  tier (entry colo region -> exit region), labelled
  "region-distance estimate, not measured"; unknown geography
  shows the entry median alone. The old >500ms "exit leg
  abnormally slow" warning is gone. Restored combinations are
  re-estimated under the new model; the trend series keeps old
  points and is labelled as containing the old model
- Exit page states the scope plainly: local evaluation verifies
  reachability, target availability and egress country only;
  true end-to-end latency is whatever the imported node measures
- Regression tests: changing local exit latency (30ms vs 1003ms)
  changes neither estimate nor score; a fast-local CN exit ranks
  behind SG/HK
- Export UUID now persists in the local SQLite settings and is
  restored on restart (user request), with a clear button. It
  stays in the local database only — never uploaded, and the db
  is gitignored / excluded from repository sync
- Delivered executable file names now carry the version
  (`RouteForgeRs-v0.6.8.exe`); old and new builds coexist in one
  directory and share the same `routeforgers.db`
- Funnel line now also shows the export-primary count
  (verified + dual + WS gate), explaining previews that show
  fewer entries than verified+dual when one entry's WS probe
  did not pass; export wording aligned to the same gate

## 0.6.7 — preselected entry export fix (field bug)

- Right-click "export this entry" now exports exactly the
  preselected row even when it fails the primary-group gates
  (verified + dual acceptance + websocket). Previously a
  dual-pass but unverified/WS-unknown preselected entry was
  filtered out of both export groups and the export page wrongly
  reported "no entry results" right after a successful scan
- The preview line flags when a preselected entry did not pass
  the verified/WS gates ("exported by your choice, may not
  connect"); a preselected IP missing from the latest scan now
  gets an accurate message instead of the generic one

## 0.6.6 — executable renamed to camel case

- The delivered Windows executable is now `RouteForgeRs.exe`
  (camel case, matching the product name) instead of
  `routeforgers.exe`. The `[[bin]]` target name carries the
  casing, so builds produce the new name directly
- The data file stays `routeforgers.db`, so existing history
  databases keep working with no migration

## 0.6.5 — dynamic-fill consistency (field screenshot)

- One progress-bar component for the top bar, per-page segmented
  bars and the dashboard task card: same height (8), radius,
  track colour and fill colours (violet = running, cyan = done).
  Previously the top bar drew its own 10px bar
- Top bar height arithmetic fixed (94 = margins + rows + gap);
  the old 92-for-94 declaration left a dark band under the
  progress row. Cancel button and data-file name get explicit
  right-edge slots and can no longer clip past the panel padding;
  the top progress bar width adapts to the window
- Dashboard stat cards are equal height: fixed title/value/sub
  slots, two-line subs truncate inside their slot instead of
  stretching one card
- Trend chart gets a padded plot area (title/date rows reserved,
  y range padded 18% both ends); points no longer touch or clip
  at the panel edges
- Missing-glyph fix: checkmark/warning symbols rendered as boxes
  under Microsoft YaHei; replaced with plain text everywhere
- Entry funnel counts on entry + combine pages (coarse ok -> fine
  -> verified -> WS ok -> dual-gate pass), so a scan ending with a
  single combination candidate explains which layer filtered the
  rest out. Combine pool rule (unchanged, now stated in the UI):
  when any entry is verified, combinations use verified entries
  only. With no verified+dual-pass entry the combine page says so
  and lists next steps instead of dressing reference combos up as
  recommendations
- Alternate-port retest: entries whose TLS is reset on the primary
  port for the verification SNI are retested on Cloudflare's other
  HTTPS ports (8443/2053/2083/2087/2096); the first answering port
  becomes the entry's port in results and export (field shape:
  fast entries all reset on 443 for the user's own domain, only a
  slow one passed). Mock testbed gains alt-port rescue/dead cases
- SNI-interference diagnosis banner when at least half of fine
  probes TLS-reset: suggests the www.cloudflare.com control test,
  alternate ports (automatic), or another domain/time window

## 0.6.4 — local mock testbed + websocket handshake probe

- WebSocket upgrade probe (v0.6.4): after TLS+HTTP verification
  passes, the fine probe performs the RFC 6455 upgrade handshake
  (path `/`, edgetunnel default) against the verification host and
  requires HTTP 101. Trace/root can pass while websocket is
  forcibly closed (field report 2026-12-26); `ws_ok`/`ws_error`
  are persisted (schema v7), shown in entry details, scored
  (+8 proven / -12 known-broken), and gate the primary export
  group whenever at least one entry in the scan proved WS works
- Local mock testbed (`src/probe/testbed.rs`, 10 tests): simulated
  edge faults on 127.0.0.1 — healthy, WS forcibly closed, WS HTTP
  403, trace without colo, trace HTTP 500, slow, TLS hang
  (timeout + retry), TLS garbage, TCP refused — run through the
  production fine-probe path with injected connector/short
  timeouts; asserts verification, failure classification, scoring
  order, dual-gate and export-primary selection. Offline and
  non-flaky; a mock is not a real-link measurement
- Fine probe refactored for injection (`probe_fine_with`:
  connector, timeout, download toggle) with identical production
  behaviour

## 0.6.3 — dual acceptance gates

- Acceptance upgraded (user decision 2026-12-26): RTT median <=130ms
  AND p95 <300ms, both hard gates (p95 was record-only before).
  Missing p95 cannot pass
- Entry scoring: dual-gate pass earns a bonus, failing either gate is
  demoted even with a lucky median (49ms median / 1067ms p95);
  entry table score cell shows pass/fail tag
- Export default group is now verified AND dual-gate-passing;
  unverified or not-passing entries form the labelled secondary
  group, excluded unless explicitly opted in
- Dashboard best-entry card, combination cards, scan-finished
  verdict, headless verdict and the acceptance-criteria dialog all
  state the dual gates
- Regression tests: 49/1067 fails, 120/250 passes, 140/200 fails,
  boundary 130/299 passes and 130/300 fails

## 0.6.2 — Windows theme fix

- Fix white menu bar / menu popups / text inputs / trend toggle on
  light-mode Windows: egui keeps separate dark/light styles and follows
  the OS theme, and the theme was only written to the then-current
  slot. The app now locks the theme to Dark and installs the same
  design-system visuals (panel/window/input fills, all five widget
  states, selection, hyperlink, warn/error, shadows, text cursor)
  into both slots, so the UI is identical regardless of OS setting
- Regression test asserts both egui theme slots carry the dark design
  system
- Separator/border lines darkened (low-contrast tokens): menu and
  panel dividers, card borders, table lines and trend grid no longer
  glare against the deep blue-violet background
- Exit-leg timing redefined: per-target median of 3 connection+TLS
  handshakes through the ProxyIP (was TCP+TLS+HTTP time-to-first-byte,
  which counted target server processing/redirects and reported
  1286ms for an SG exit); failed/timed-out targets are marked and
  excluded; exit leg is the median of per-target medians (was mean).
  Definition labelled on the exit and combination pages
- Unknown colo now carries its reason (timeout/reset/no-colo/...)
  in the entry table, dashboard and combination cards; verification
  host input is normalized (scheme/path/port stripped) and saved
  before scanning, so one-click optimize uses the typed domain
- Combination honesty: estimates over 500ms are flagged
  "exit leg abnormally slow, not recommended" in amber instead of
  being packaged as a normal Top-1

## 0.6.1 — layout, interaction & scoring polish

- Commercial-style top menu bar （扫描/导出/监控/设置/帮助） sharing the
  same logic as page buttons, incl. about + acceptance-criteria dialogs
- Data-first layout on every page: scan/exit parameters collapse into a
  compact toolbar (closed by default, one-line summary), combine
  progress strip shrinks, export form goes horizontal; tables, cards,
  preview and logs fill the remaining height at 1280x800 and 1024x640
- Secondary-button contrast fix (deep fill + light text in all states,
  readable disabled state); explicit dark text-edit background/text so
  no white inputs on Windows; checkbox labels full-contrast
- Mouse interaction in data areas: left-click row/card selection with
  highlight, right-click context menus (copy IP / IP:port / edgetunnel
  line, export-this-entry, detail popup; exit and combination menus),
  copy toast feedback; export preview is drag-selectable (Ctrl+C) with
  right-click copy-all / copy-selection
- Entry scoring model fixed: p95/jitter heavily penalized, unverified
  entries (TLS/trace failed) strongly demoted, verified entries bonused
  — a 57ms-median/1067ms-p95 unverified entry can no longer rank first
- Verification host editable in the entry toolbar (use your own
  edgetunnel domain for /cdn-cgi/trace when www.cloudflare.com SNI is
  interfered with); TLS timeout widened to 8s with one retry on
  timeout/reset; failure reasons classified (timeout/reset/cert) and
  shown in-table instead of a bare dash (schema v5 `error` column);
  response reading finishes on Content-Length/chunked completeness
  instead of waiting for connection close (keep-alive edges)
- Export defaults to verified entries only within a median threshold
  (default <=130ms); unverified entries are excluded unless explicitly
  included, then grouped and labelled. Verified means TLS+HTTP probe
  against the verification host succeeded (trace, root-path fallback;
  schema v6 `http_ok`) — TCP/download success alone does not count,
  since per-IP SNI usability varies (websocket resets). Export count
  presets 10/20/50; fine-probe count adjustable up to 500

## 0.6.0 — G5 monitoring & history

- Scheduled monitor re-tests of current top entries (interval +
  degradation threshold persisted, countdown on config page, manual
  re-test button, segmented progress, top-bar global progress)
- Degradation banner with one-click new-config copy / re-optimize;
  monitor log persisted (`monitor_log`, schema v4) and listed
- Dashboard trend chart reads real SQLite history (entry median /
  combination estimate toggle, min/max/latest labels, empty states)

## 0.5.0 — G4 combination recommendation

- Combination engine: top entries x top exits -> Top-5 with estimated
  total latency model and bottleneck explanation, persisted to
  `combinations` (schema v3), restored on startup
- Combine page: three-segment optimize progress, one-click optimize
  (entry -> exit -> combine chained, cancellable from top bar),
  compute-from-existing-data button
- Dashboard cards now real: best entry / best exit / estimated total /
  combined score; one-click optimize enabled

## 0.4.0 — G3 exit evaluation + global progress

- Exit page wired: editable ProxyIP source list + optional remote https
  sources (cached), TCP coarse screen, then target-site latency matrix
  (default claude.ai/chatgpt.com/google/github) through each ProxyIP
  via SNI forwarding, egress IP/country from trace, exit scoring with
  SG/JP/KR preference and HK warning; results in
  `exit_results`/`target_latencies` (schema v2)
- Global progress system: top bar shows running task, phase,
  percentage, counts, elapsed/ETA and cancel on every page; segmented
  coarse/fine bars on entry/exit pages; dashboard task-status card
- `--autostart entry|exit|optimize` for automation/screenshots

## 0.3.0 — G2 config export

- Config page export wired: edgetunnel custom-preferred lines (verified
  `IP:port#remark` format, editable template), V2rayN vless:// links,
  Clash/mihomo YAML fragment, plain IP:port list — generated from the
  latest entry scan's top N with live preview and one-click copy
- UUID entered per export, never persisted; domain/path/top-N/template
  persist in settings; export events logged to `exports_log`
- Pure generation functions snapshot-tested for all four formats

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
