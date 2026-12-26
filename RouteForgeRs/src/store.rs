//! SQLite storage: a dedicated DB actor thread exclusively owns the
//! connection. GUI and probe threads send commands over a bounded channel
//! and never touch the connection or contend on locks. Writes that can be
//! fire-and-forget (settings) never block the GUI; reads used at startup
//! reply over a oneshot channel. Batch result inserts run in one transaction.
//!
//! All runtime/result data lives in one `routeforgers.db` file next to the
//! executable (or `--db <path>`).

use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, SyncSender};

pub const SCHEMA_VERSION: i64 = 9;
const COMMAND_CHANNEL_CAPACITY: usize = 128;

/// Summary of the most recent run, for the status bar / dashboard.
#[derive(Debug, Clone, PartialEq)]
pub struct LatestRun {
    pub id: i64,
    pub started_at: String,
    pub kind: String,
    pub network_label: String,
    pub status: String,
    pub best_tcp_median_ms: Option<f64>,
    pub best_tcp_p95_ms: Option<f64>,
}

/// One entry result row for batch insert (G1 scan results).
#[derive(Debug, Clone)]
pub struct EntryResultRow {
    pub ip: String,
    pub port: u16,
    pub tcp_median_ms: Option<f64>,
    pub tcp_p95_ms: Option<f64>,
    pub tls_ms: Option<f64>,
    pub download_mbps: Option<f64>,
    pub colo: Option<String>,
    pub score: Option<f64>,
    pub rank: Option<i64>,
    /// Fine-probe failure classification (e.g. tls:timeout), if any.
    pub error: Option<String>,
    /// TLS+HTTP probe against verification host succeeded.
    pub http_ok: bool,
    /// WebSocket upgrade probe result (v0.6.4); None = not probed.
    pub ws_ok: Option<bool>,
    pub ws_error: Option<String>,
    /// (latency_ms, ok, error) per attempted TCP sample.
    pub samples: Vec<(Option<f64>, bool, Option<String>)>,
}

/// (target host, median_ms, p95_ms, ok_count, attempts, error)
pub type TargetRow = (String, Option<f64>, Option<f64>, i64, i64, Option<String>);

/// One exit result row for batch insert (G3), with its target matrix.
#[derive(Debug, Clone)]
pub struct ExitResultRow {
    pub host: String,
    pub port: u16,
    pub label: String,
    pub country: Option<String>,
    pub exit_ip: Option<String>,
    pub colo: Option<String>,
    pub tcp_median_ms: Option<f64>,
    pub tcp_p95_ms: Option<f64>,
    pub score: Option<f64>,
    pub rank: Option<i64>,
    pub error: Option<String>,
    pub targets: Vec<TargetRow>,
}

/// One combination row (G4), denormalized entry/exit identifiers.
#[derive(Debug, Clone)]
pub struct CombinationRow {
    pub entry_ip: String,
    pub entry_port: u16,
    pub colo: Option<String>,
    pub entry_median_ms: f64,
    pub exit_host: String,
    pub exit_country: Option<String>,
    pub exit_ip: Option<String>,
    pub est_total_ms: f64,
    pub score: f64,
    pub bottleneck: String,
    pub rank: i64,
}

/// One end-to-end combination result row (v0.7.0).
#[derive(Debug, Clone)]
pub struct E2eResultRow {
    pub entry_ip: String,
    pub entry_port: u16,
    pub colo: Option<String>,
    pub proxyip: Option<String>,
    pub proxy_country: Option<String>,
    pub phase: i64,
    pub target_host: String,
    pub median_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub steady_median_ms: Option<f64>,
    pub steady_p95_ms: Option<f64>,
    pub ok_count: i64,
    pub attempts: i64,
    pub tcp_ms: Option<f64>,
    pub tls_ms: Option<f64>,
    pub ws_ms: Option<f64>,
    pub inner_ms: Option<f64>,
    pub http_status: Option<i64>,
    pub error: Option<String>,
    pub rank: i64,
}

pub type HistorySeries = Vec<(String, f64)>;
pub type MonitorLogRow = (String, String, String, bool);

type Reply<T> = Sender<Result<T, String>>;

enum Command {
    GetSetting(String, Reply<Option<String>>),
    SetSetting(String, String, Option<Reply<()>>),
    SaveSettings(Vec<(String, String)>),
    LatestRun(Reply<Option<LatestRun>>),
    CountRuns(Reply<i64>),
    UserVersion(Reply<i64>),
    GetSourceCache(String, Reply<Option<(String, String)>>),
    PutSourceCache {
        name: String,
        fetched_at: String,
        content: String,
        reply: Reply<()>,
    },
    LatestEntryResults(usize, Reply<Vec<EntryResultRow>>),
    LogExport {
        created_at: String,
        format: String,
        summary: String,
    },
    CountExports(Reply<i64>),
    InsertExitRun {
        started_at: String,
        finished_at: String,
        network_label: String,
        params_json: String,
        status: String,
        rows: Vec<ExitResultRow>,
        reply: Reply<i64>,
    },
    LatestExitResults(usize, Reply<Vec<ExitResultRow>>),
    InsertCombineRun {
        started_at: String,
        network_label: String,
        rows: Vec<CombinationRow>,
    },
    LatestCombinations(usize, Reply<Vec<CombinationRow>>),
    InsertE2eRun {
        started_at: String,
        finished_at: String,
        network_label: String,
        params_json: String,
        status: String,
        rows: Vec<E2eResultRow>,
        reply: Reply<i64>,
    },
    LatestE2eResults(usize, Reply<Vec<E2eResultRow>>),
    LatestRunOfKind(String, Reply<Option<LatestRun>>),
    LogMonitor {
        created_at: String,
        kind: String,
        detail: String,
        degraded: bool,
    },
    MonitorLogs(usize, Reply<Vec<MonitorLogRow>>),
    History(Reply<(HistorySeries, HistorySeries)>),
    /// Insert a finished entry-scan run + all rows in one transaction.
    InsertEntryRun {
        started_at: String,
        finished_at: String,
        network_label: String,
        params_json: String,
        status: String,
        rows: Vec<EntryResultRow>,
        reply: Reply<i64>,
    },
}

/// Cloneable handle to the DB actor thread.
#[derive(Clone)]
pub struct DbHandle {
    tx: SyncSender<Command>,
    pub path: PathBuf,
}

impl DbHandle {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        Self::from_connection(conn, path.to_path_buf())
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        Self::from_connection(conn, PathBuf::from(":memory:"))
    }

    fn from_connection(conn: Connection, path: PathBuf) -> Result<Self, String> {
        let mut db = Db { conn };
        db.init()?;
        let (tx, rx) = std::sync::mpsc::sync_channel(COMMAND_CHANNEL_CAPACITY);
        std::thread::Builder::new()
            .name("routeforgers-db".to_string())
            .spawn(move || db_actor_loop(db, rx))
            .map_err(|e| e.to_string())?;
        Ok(Self { tx, path })
    }

    fn request<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> Result<T, String> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.tx
            .send(make(reply_tx))
            .map_err(|_| "db thread gone".to_string())?;
        reply_rx.recv().map_err(|_| "db thread gone".to_string())?
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let key = key.to_string();
        self.request(|r| Command::GetSetting(key, r))
    }

    pub fn get_setting_or(&self, key: &str, default: &str) -> String {
        match self.get_setting(key) {
            Ok(Some(v)) => v,
            _ => default.to_string(),
        }
    }

    /// Blocking set (startup/tests). GUI code uses `save_settings_async`.
    #[allow(dead_code)] // used by tests now, GUI/probe wiring in G1
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let (k, v) = (key.to_string(), value.to_string());
        self.request(|r| Command::SetSetting(k, v, Some(r)))
    }

    /// Fire-and-forget settings save: never blocks the GUI thread.
    pub fn save_settings_async(&self, pairs: Vec<(String, String)>) {
        if self.tx.try_send(Command::SaveSettings(pairs)).is_err() {
            eprintln!("[routeforgers] db command queue full/closed; settings save dropped");
        }
    }

    pub fn latest_run(&self) -> Result<Option<LatestRun>, String> {
        self.request(Command::LatestRun)
    }

    #[allow(dead_code)] // used by tests now, GUI/probe wiring in G1
    pub fn count_runs(&self) -> Result<i64, String> {
        self.request(Command::CountRuns)
    }

    #[allow(dead_code)] // used by tests now, GUI/probe wiring in G1
    pub fn user_version(&self) -> Result<i64, String> {
        self.request(Command::UserVersion)
    }

    pub fn insert_entry_run(
        &self,
        started_at: String,
        finished_at: String,
        network_label: String,
        params_json: String,
        status: String,
        rows: Vec<EntryResultRow>,
    ) -> Result<i64, String> {
        self.request(|reply| Command::InsertEntryRun {
            started_at,
            finished_at,
            network_label,
            params_json,
            status,
            rows,
            reply,
        })
    }

    pub fn get_source_cache(&self, name: &str) -> Result<Option<(String, String)>, String> {
        let name = name.to_string();
        self.request(|r| Command::GetSourceCache(name, r))
    }

    pub fn put_source_cache(
        &self,
        name: &str,
        fetched_at: &str,
        content: &str,
    ) -> Result<(), String> {
        let (name, fetched_at, content) = (
            name.to_string(),
            fetched_at.to_string(),
            content.to_string(),
        );
        self.request(|reply| Command::PutSourceCache {
            name,
            fetched_at,
            content,
            reply,
        })
    }

    pub fn latest_entry_results(&self, limit: usize) -> Result<Vec<EntryResultRow>, String> {
        self.request(|r| Command::LatestEntryResults(limit, r))
    }

    /// Record an export in `exports_log` (fire-and-forget; summary must
    /// never contain credentials such as UUIDs).
    pub fn log_export_async(&self, created_at: String, format: String, summary: String) {
        let _ = self.tx.try_send(Command::LogExport {
            created_at,
            format,
            summary,
        });
    }

    #[allow(dead_code)] // tests / future history view
    pub fn count_exports(&self) -> Result<i64, String> {
        self.request(Command::CountExports)
    }

    pub fn insert_exit_run(
        &self,
        started_at: String,
        finished_at: String,
        network_label: String,
        params_json: String,
        status: String,
        rows: Vec<ExitResultRow>,
    ) -> Result<i64, String> {
        self.request(|reply| Command::InsertExitRun {
            started_at,
            finished_at,
            network_label,
            params_json,
            status,
            rows,
            reply,
        })
    }

    pub fn latest_exit_results(&self, limit: usize) -> Result<Vec<ExitResultRow>, String> {
        self.request(|r| Command::LatestExitResults(limit, r))
    }

    pub fn insert_combine_run_async(
        &self,
        started_at: String,
        network_label: String,
        rows: Vec<CombinationRow>,
    ) {
        let _ = self.tx.try_send(Command::InsertCombineRun {
            started_at,
            network_label,
            rows,
        });
    }

    pub fn latest_combinations(&self, limit: usize) -> Result<Vec<CombinationRow>, String> {
        self.request(|r| Command::LatestCombinations(limit, r))
    }

    pub fn insert_e2e_run(
        &self,
        started_at: String,
        finished_at: String,
        network_label: String,
        params_json: String,
        status: String,
        rows: Vec<E2eResultRow>,
    ) -> Result<i64, String> {
        self.request(|reply| Command::InsertE2eRun {
            started_at,
            finished_at,
            network_label,
            params_json,
            status,
            rows,
            reply,
        })
    }

    pub fn latest_e2e_results(&self, limit: usize) -> Result<Vec<E2eResultRow>, String> {
        self.request(|r| Command::LatestE2eResults(limit, r))
    }

    pub fn latest_run_of_kind(&self, kind: &str) -> Result<Option<LatestRun>, String> {
        let kind = kind.to_string();
        self.request(|r| Command::LatestRunOfKind(kind, r))
    }

    pub fn log_monitor_async(
        &self,
        created_at: String,
        kind: String,
        detail: String,
        degraded: bool,
    ) {
        let _ = self.tx.try_send(Command::LogMonitor {
            created_at,
            kind,
            detail,
            degraded,
        });
    }

    pub fn monitor_logs(&self, limit: usize) -> Result<Vec<MonitorLogRow>, String> {
        self.request(|r| Command::MonitorLogs(limit, r))
    }

    /// (entry best-median history, combination est-total history),
    /// oldest first, for trend charts.
    pub fn history(&self) -> Result<(HistorySeries, HistorySeries), String> {
        self.request(Command::History)
    }
}

fn db_actor_loop(mut db: Db, rx: Receiver<Command>) {
    // Exits when every DbHandle is dropped (channel closed).
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Command::GetSetting(key, reply) => {
                let _ = reply.send(db.get_setting(&key));
            }
            Command::SetSetting(key, value, reply) => {
                let result = db.set_setting(&key, &value);
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                }
            }
            Command::SaveSettings(pairs) => {
                if let Err(e) = db.save_settings(&pairs) {
                    eprintln!("[routeforgers] settings save failed: {e}");
                }
            }
            Command::LatestRun(reply) => {
                let _ = reply.send(db.latest_run());
            }
            Command::CountRuns(reply) => {
                let _ = reply.send(db.count_runs());
            }
            Command::UserVersion(reply) => {
                let _ = reply.send(db.user_version());
            }
            Command::GetSourceCache(name, reply) => {
                let _ = reply.send(db.get_source_cache(&name));
            }
            Command::PutSourceCache {
                name,
                fetched_at,
                content,
                reply,
            } => {
                let _ = reply.send(db.put_source_cache(&name, &fetched_at, &content));
            }
            Command::LatestEntryResults(limit, reply) => {
                let _ = reply.send(db.latest_entry_results(limit));
            }
            Command::LogExport {
                created_at,
                format,
                summary,
            } => {
                if let Err(e) = db.log_export(&created_at, &format, &summary) {
                    eprintln!("[routeforgers] export log failed: {e}");
                }
            }
            Command::CountExports(reply) => {
                let _ = reply.send(db.count_exports());
            }
            Command::InsertExitRun {
                started_at,
                finished_at,
                network_label,
                params_json,
                status,
                rows,
                reply,
            } => {
                let _ = reply.send(db.insert_exit_run(
                    &started_at,
                    &finished_at,
                    &network_label,
                    &params_json,
                    &status,
                    &rows,
                ));
            }
            Command::LatestExitResults(limit, reply) => {
                let _ = reply.send(db.latest_exit_results(limit));
            }
            Command::InsertCombineRun {
                started_at,
                network_label,
                rows,
            } => {
                if let Err(e) = db.insert_combine_run(&started_at, &network_label, &rows) {
                    eprintln!("[routeforgers] combine save failed: {e}");
                }
            }
            Command::LatestCombinations(limit, reply) => {
                let _ = reply.send(db.latest_combinations(limit));
            }
            Command::InsertE2eRun {
                started_at,
                finished_at,
                network_label,
                params_json,
                status,
                rows,
                reply,
            } => {
                let _ = reply.send(db.insert_e2e_run(
                    &started_at,
                    &finished_at,
                    &network_label,
                    &params_json,
                    &status,
                    &rows,
                ));
            }
            Command::LatestE2eResults(limit, reply) => {
                let _ = reply.send(db.latest_e2e_results(limit));
            }
            Command::LatestRunOfKind(kind, reply) => {
                let _ = reply.send(db.latest_run_of_kind(&kind));
            }
            Command::LogMonitor {
                created_at,
                kind,
                detail,
                degraded,
            } => {
                if let Err(e) = db.log_monitor(&created_at, &kind, &detail, degraded) {
                    eprintln!("[routeforgers] monitor log failed: {e}");
                }
            }
            Command::MonitorLogs(limit, reply) => {
                let _ = reply.send(db.monitor_logs(limit));
            }
            Command::History(reply) => {
                let _ = reply.send(db.history());
            }
            Command::InsertEntryRun {
                started_at,
                finished_at,
                network_label,
                params_json,
                status,
                rows,
                reply,
            } => {
                let _ = reply.send(db.insert_entry_run(
                    &started_at,
                    &finished_at,
                    &network_label,
                    &params_json,
                    &status,
                    &rows,
                ));
            }
        }
    }
}

/// The connection owner. Only the DB actor thread ever touches this.
struct Db {
    conn: Connection,
}

impl Db {
    fn init(&mut self) -> Result<(), String> {
        self.conn
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| e.to_string())?;
        self.conn
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| e.to_string())?;
        self.migrate()
    }

    fn migrate(&mut self) -> Result<(), String> {
        let version = self.user_version()?;
        if version < 1 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            tx.execute_batch(
                "
                CREATE TABLE runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    kind TEXT NOT NULL CHECK (kind IN ('entry','exit','combine','watch')),
                    started_at TEXT NOT NULL,
                    finished_at TEXT,
                    network_label TEXT NOT NULL DEFAULT '',
                    params_json TEXT NOT NULL DEFAULT '{}',
                    status TEXT NOT NULL DEFAULT 'running'
                );
                CREATE TABLE entry_results (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
                    ip TEXT NOT NULL,
                    port INTEGER NOT NULL,
                    tcp_median_ms REAL,
                    tcp_p95_ms REAL,
                    tls_ms REAL,
                    download_mbps REAL,
                    colo TEXT,
                    score REAL,
                    rank INTEGER
                );
                CREATE INDEX idx_entry_results_run ON entry_results(run_id, rank);
                CREATE TABLE probe_samples (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    result_id INTEGER NOT NULL REFERENCES entry_results(id) ON DELETE CASCADE,
                    seq INTEGER NOT NULL,
                    latency_ms REAL,
                    ok INTEGER NOT NULL DEFAULT 1,
                    error TEXT
                );
                CREATE TABLE sources_cache (
                    name TEXT PRIMARY KEY,
                    fetched_at TEXT NOT NULL,
                    content TEXT NOT NULL,
                    expires_at TEXT
                );
                CREATE TABLE settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                CREATE TABLE exports_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    created_at TEXT NOT NULL,
                    format TEXT NOT NULL,
                    run_id INTEGER REFERENCES runs(id),
                    summary TEXT NOT NULL DEFAULT ''
                );
                ",
            )
            .map_err(|e| e.to_string())?;
            tx.pragma_update(None, "user_version", 1)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 2 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            tx.execute_batch(
                "
                CREATE TABLE exit_results (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
                    host TEXT NOT NULL,
                    port INTEGER NOT NULL,
                    label TEXT NOT NULL DEFAULT '',
                    country TEXT,
                    exit_ip TEXT,
                    colo TEXT,
                    tcp_median_ms REAL,
                    tcp_p95_ms REAL,
                    score REAL,
                    rank INTEGER,
                    error TEXT
                );
                CREATE INDEX idx_exit_results_run ON exit_results(run_id, rank);
                CREATE TABLE target_latencies (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    exit_id INTEGER NOT NULL REFERENCES exit_results(id) ON DELETE CASCADE,
                    target_host TEXT NOT NULL,
                    median_ms REAL,
                    p95_ms REAL,
                    ok_count INTEGER NOT NULL DEFAULT 0,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    error TEXT
                );
                ",
            )
            .map_err(|e| e.to_string())?;
            tx.pragma_update(None, "user_version", 2)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 3 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            tx.execute_batch(
                "
                CREATE TABLE combinations (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
                    entry_ip TEXT NOT NULL,
                    entry_port INTEGER NOT NULL,
                    colo TEXT,
                    entry_median_ms REAL NOT NULL,
                    exit_host TEXT NOT NULL,
                    exit_country TEXT,
                    exit_ip TEXT,
                    est_total_ms REAL NOT NULL,
                    score REAL NOT NULL,
                    bottleneck TEXT NOT NULL DEFAULT '',
                    rank INTEGER NOT NULL
                );
                CREATE INDEX idx_combinations_run ON combinations(run_id, rank);
                ",
            )
            .map_err(|e| e.to_string())?;
            tx.pragma_update(None, "user_version", 3)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 4 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            tx.execute_batch(
                "
                CREATE TABLE monitor_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    created_at TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    detail TEXT NOT NULL DEFAULT '',
                    degraded INTEGER NOT NULL DEFAULT 0
                );
                ",
            )
            .map_err(|e| e.to_string())?;
            tx.pragma_update(None, "user_version", 4)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 5 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            // v0.6.1: persist fine-probe failure reason per entry so the
            // table can show 超时/重置/证书 instead of a bare dash.
            let has_error: bool = tx
                .prepare("SELECT error FROM entry_results LIMIT 0")
                .is_ok();
            if !has_error {
                tx.execute_batch("ALTER TABLE entry_results ADD COLUMN error TEXT;")
                    .map_err(|e| e.to_string())?;
            }
            tx.pragma_update(None, "user_version", 5)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 6 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            let has_col: bool = tx
                .prepare("SELECT http_ok FROM entry_results LIMIT 0")
                .is_ok();
            if !has_col {
                tx.execute_batch(
                    "ALTER TABLE entry_results ADD COLUMN http_ok INTEGER NOT NULL DEFAULT 0;",
                )
                .map_err(|e| e.to_string())?;
            }
            tx.pragma_update(None, "user_version", 6)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 7 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            // v0.6.4: websocket handshake probe result per entry.
            let has_col: bool = tx
                .prepare("SELECT ws_ok FROM entry_results LIMIT 0")
                .is_ok();
            if !has_col {
                tx.execute_batch(
                    "ALTER TABLE entry_results ADD COLUMN ws_ok INTEGER;
                     ALTER TABLE entry_results ADD COLUMN ws_error TEXT;",
                )
                .map_err(|e| e.to_string())?;
            }
            tx.pragma_update(None, "user_version", 7)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        if version < 8 {
            // v0.7.0: end-to-end combination results. The runs.kind
            // CHECK constraint predates the 'e2e' kind, so rebuild
            // the runs table (foreign_keys toggled outside the tx).
            self.conn
                .pragma_update(None, "foreign_keys", "OFF")
                .map_err(|e| e.to_string())?;
            let result = (|| -> Result<(), String> {
                let tx = self.conn.transaction().map_err(|e| e.to_string())?;
                tx.execute_batch(
                    "
                    CREATE TABLE runs_new (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        kind TEXT NOT NULL CHECK (kind IN ('entry','exit','combine','watch','e2e')),
                        started_at TEXT NOT NULL,
                        finished_at TEXT,
                        network_label TEXT NOT NULL DEFAULT '',
                        params_json TEXT NOT NULL DEFAULT '{}',
                        status TEXT NOT NULL DEFAULT 'running'
                    );
                    INSERT INTO runs_new SELECT * FROM runs;
                    DROP TABLE runs;
                    ALTER TABLE runs_new RENAME TO runs;
                    CREATE TABLE e2e_results (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
                        entry_ip TEXT NOT NULL,
                        entry_port INTEGER NOT NULL,
                        colo TEXT,
                        proxyip TEXT,
                        proxy_country TEXT,
                        phase INTEGER NOT NULL DEFAULT 1,
                        target_host TEXT NOT NULL DEFAULT '',
                        median_ms REAL,
                        p95_ms REAL,
                        ok_count INTEGER NOT NULL DEFAULT 0,
                        attempts INTEGER NOT NULL DEFAULT 0,
                        tcp_ms REAL,
                        tls_ms REAL,
                        ws_ms REAL,
                        inner_ms REAL,
                        http_status INTEGER,
                        error TEXT,
                        rank INTEGER NOT NULL DEFAULT 0
                    );
                    CREATE INDEX idx_e2e_results_run ON e2e_results(run_id, rank);
                    ",
                )
                .map_err(|e| e.to_string())?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|e| e.to_string())?;
                tx.commit().map_err(|e| e.to_string())
            })();
            self.conn
                .pragma_update(None, "foreign_keys", "ON")
                .map_err(|e| e.to_string())?;
            result?;
        }
        if version < 9 {
            // v0.7.1: steady-state e2e metric columns.
            let has_col: bool = self
                .conn
                .prepare("SELECT steady_median_ms FROM e2e_results LIMIT 0")
                .is_ok();
            if !has_col {
                self.conn
                    .execute_batch(
                        "ALTER TABLE e2e_results ADD COLUMN steady_median_ms REAL;
                         ALTER TABLE e2e_results ADD COLUMN steady_p95_ms REAL;",
                    )
                    .map_err(|e| e.to_string())?;
            }
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn user_version(&self) -> Result<i64, String> {
        self.conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO settings(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn save_settings(&mut self, pairs: &[(String, String)]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        for (k, v) in pairs {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    fn latest_run(&self) -> Result<Option<LatestRun>, String> {
        self.conn
            .query_row(
                "SELECT r.id, r.started_at, r.kind, r.network_label, r.status,
                        (SELECT MIN(tcp_median_ms) FROM entry_results WHERE run_id = r.id),
                        (SELECT tcp_p95_ms FROM entry_results WHERE run_id = r.id
                         AND tcp_median_ms IS NOT NULL ORDER BY tcp_median_ms ASC LIMIT 1)
                 FROM runs r WHERE r.kind = 'entry' ORDER BY r.id DESC LIMIT 1",
                [],
                |r| {
                    Ok(LatestRun {
                        id: r.get(0)?,
                        started_at: r.get(1)?,
                        kind: r.get(2)?,
                        network_label: r.get(3)?,
                        status: r.get(4)?,
                        best_tcp_median_ms: r.get(5)?,
                        best_tcp_p95_ms: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    fn count_runs(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    fn get_source_cache(&self, name: &str) -> Result<Option<(String, String)>, String> {
        self.conn
            .query_row(
                "SELECT fetched_at, content FROM sources_cache WHERE name = ?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    fn put_source_cache(&self, name: &str, fetched_at: &str, content: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO sources_cache(name, fetched_at, content) VALUES(?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET fetched_at = excluded.fetched_at,
                     content = excluded.content",
                params![name, fetched_at, content],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn latest_entry_results(&self, limit: usize) -> Result<Vec<EntryResultRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ip, port, tcp_median_ms, tcp_p95_ms, tls_ms, download_mbps,
                        colo, score, rank, error, http_ok, ws_ok, ws_error
                 FROM entry_results
                 WHERE run_id = (SELECT MAX(id) FROM runs WHERE kind = 'entry')
                 ORDER BY rank IS NULL, rank ASC, score DESC
                 LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                Ok(EntryResultRow {
                    ip: r.get(0)?,
                    port: r.get::<_, i64>(1)? as u16,
                    tcp_median_ms: r.get(2)?,
                    tcp_p95_ms: r.get(3)?,
                    tls_ms: r.get(4)?,
                    download_mbps: r.get(5)?,
                    colo: r.get(6)?,
                    score: r.get(7)?,
                    rank: r.get(8)?,
                    error: r.get(9)?,
                    http_ok: r.get::<_, i64>(10)? != 0,
                    ws_ok: r.get::<_, Option<i64>>(11)?.map(|v| v != 0),
                    ws_error: r.get(12)?,
                    samples: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn log_export(&self, created_at: &str, format: &str, summary: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO exports_log(created_at, format, run_id, summary)
                 VALUES(?1, ?2, (SELECT MAX(id) FROM runs WHERE kind = 'entry'), ?3)",
                params![created_at, format, summary],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn count_exports(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM exports_log", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    fn insert_exit_run(
        &mut self,
        started_at: &str,
        finished_at: &str,
        network_label: &str,
        params_json: &str,
        status: &str,
        rows: &[ExitResultRow],
    ) -> Result<i64, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO runs(kind, started_at, finished_at, network_label, params_json, status)
             VALUES('exit', ?1, ?2, ?3, ?4, ?5)",
            params![started_at, finished_at, network_label, params_json, status],
        )
        .map_err(|e| e.to_string())?;
        let run_id = tx.last_insert_rowid();
        for row in rows {
            tx.execute(
                "INSERT INTO exit_results
                 (run_id, host, port, label, country, exit_ip, colo, tcp_median_ms, tcp_p95_ms, score, rank, error)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    run_id, row.host, row.port, row.label, row.country, row.exit_ip,
                    row.colo, row.tcp_median_ms, row.tcp_p95_ms, row.score, row.rank,
                    row.error
                ],
            )
            .map_err(|e| e.to_string())?;
            let exit_id = tx.last_insert_rowid();
            for (host, median, p95, ok, attempts, error) in &row.targets {
                tx.execute(
                    "INSERT INTO target_latencies(exit_id, target_host, median_ms, p95_ms, ok_count, attempts, error)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![exit_id, host, median, p95, ok, attempts, error],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(run_id)
    }

    fn latest_exit_results(&self, limit: usize) -> Result<Vec<ExitResultRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, host, port, label, country, exit_ip, colo,
                        tcp_median_ms, tcp_p95_ms, score, rank, error
                 FROM exit_results
                 WHERE run_id = (SELECT MAX(id) FROM runs WHERE kind = 'exit')
                 ORDER BY rank IS NULL, rank ASC, score DESC
                 LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let base = stmt
            .query_map([limit as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    ExitResultRow {
                        host: r.get(1)?,
                        port: r.get::<_, i64>(2)? as u16,
                        label: r.get(3)?,
                        country: r.get(4)?,
                        exit_ip: r.get(5)?,
                        colo: r.get(6)?,
                        tcp_median_ms: r.get(7)?,
                        tcp_p95_ms: r.get(8)?,
                        score: r.get(9)?,
                        rank: r.get(10)?,
                        error: r.get(11)?,
                        targets: Vec::new(),
                    },
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(base.len());
        for (exit_id, mut row) in base {
            let mut tstmt = self
                .conn
                .prepare(
                    "SELECT target_host, median_ms, p95_ms, ok_count, attempts, error
                     FROM target_latencies WHERE exit_id = ?1 ORDER BY id",
                )
                .map_err(|e| e.to_string())?;
            row.targets = tstmt
                .query_map([exit_id], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            out.push(row);
        }
        Ok(out)
    }

    fn latest_run_of_kind(&self, kind: &str) -> Result<Option<LatestRun>, String> {
        self.conn
            .query_row(
                "SELECT id, started_at, kind, network_label, status, NULL, NULL
                 FROM runs WHERE kind = ?1 ORDER BY id DESC LIMIT 1",
                [kind],
                |r| {
                    Ok(LatestRun {
                        id: r.get(0)?,
                        started_at: r.get(1)?,
                        kind: r.get(2)?,
                        network_label: r.get(3)?,
                        status: r.get(4)?,
                        best_tcp_median_ms: r.get(5)?,
                        best_tcp_p95_ms: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    fn insert_combine_run(
        &mut self,
        started_at: &str,
        network_label: &str,
        rows: &[CombinationRow],
    ) -> Result<i64, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO runs(kind, started_at, finished_at, network_label, params_json, status)
             VALUES('combine', ?1, ?1, ?2, '{}', 'done')",
            params![started_at, network_label],
        )
        .map_err(|e| e.to_string())?;
        let run_id = tx.last_insert_rowid();
        for row in rows {
            tx.execute(
                "INSERT INTO combinations
                 (run_id, entry_ip, entry_port, colo, entry_median_ms, exit_host,
                  exit_country, exit_ip, est_total_ms, score, bottleneck, rank)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    run_id,
                    row.entry_ip,
                    row.entry_port,
                    row.colo,
                    row.entry_median_ms,
                    row.exit_host,
                    row.exit_country,
                    row.exit_ip,
                    row.est_total_ms,
                    row.score,
                    row.bottleneck,
                    row.rank
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(run_id)
    }

    fn latest_combinations(&self, limit: usize) -> Result<Vec<CombinationRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT entry_ip, entry_port, colo, entry_median_ms, exit_host,
                        exit_country, exit_ip, est_total_ms, score, bottleneck, rank
                 FROM combinations
                 WHERE run_id = (SELECT MAX(id) FROM runs WHERE kind = 'combine')
                 ORDER BY rank ASC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                Ok(CombinationRow {
                    entry_ip: r.get(0)?,
                    entry_port: r.get::<_, i64>(1)? as u16,
                    colo: r.get(2)?,
                    entry_median_ms: r.get(3)?,
                    exit_host: r.get(4)?,
                    exit_country: r.get(5)?,
                    exit_ip: r.get(6)?,
                    est_total_ms: r.get(7)?,
                    score: r.get(8)?,
                    bottleneck: r.get(9)?,
                    rank: r.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn insert_e2e_run(
        &mut self,
        started_at: &str,
        finished_at: &str,
        network_label: &str,
        params_json: &str,
        status: &str,
        rows: &[E2eResultRow],
    ) -> Result<i64, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO runs(kind, started_at, finished_at, network_label, params_json, status)
             VALUES('e2e', ?1, ?2, ?3, ?4, ?5)",
            params![started_at, finished_at, network_label, params_json, status],
        )
        .map_err(|e| e.to_string())?;
        let run_id = tx.last_insert_rowid();
        for row in rows {
            tx.execute(
                "INSERT INTO e2e_results
                 (run_id, entry_ip, entry_port, colo, proxyip, proxy_country, phase,
                  target_host, median_ms, p95_ms, steady_median_ms, steady_p95_ms,
                  ok_count, attempts, tcp_ms, tls_ms,
                  ws_ms, inner_ms, http_status, error, rank)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                        ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    run_id,
                    row.entry_ip,
                    row.entry_port,
                    row.colo,
                    row.proxyip,
                    row.proxy_country,
                    row.phase,
                    row.target_host,
                    row.median_ms,
                    row.p95_ms,
                    row.steady_median_ms,
                    row.steady_p95_ms,
                    row.ok_count,
                    row.attempts,
                    row.tcp_ms,
                    row.tls_ms,
                    row.ws_ms,
                    row.inner_ms,
                    row.http_status,
                    row.error,
                    row.rank
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(run_id)
    }

    fn latest_e2e_results(&self, limit: usize) -> Result<Vec<E2eResultRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT entry_ip, entry_port, colo, proxyip, proxy_country, phase,
                        target_host, median_ms, p95_ms, steady_median_ms, steady_p95_ms,
                        ok_count, attempts, tcp_ms,
                        tls_ms, ws_ms, inner_ms, http_status, error, rank
                 FROM e2e_results
                 WHERE run_id = (SELECT MAX(id) FROM runs WHERE kind = 'e2e')
                 ORDER BY rank ASC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                Ok(E2eResultRow {
                    entry_ip: r.get(0)?,
                    entry_port: r.get::<_, i64>(1)? as u16,
                    colo: r.get(2)?,
                    proxyip: r.get(3)?,
                    proxy_country: r.get(4)?,
                    phase: r.get(5)?,
                    target_host: r.get(6)?,
                    median_ms: r.get(7)?,
                    p95_ms: r.get(8)?,
                    steady_median_ms: r.get(9)?,
                    steady_p95_ms: r.get(10)?,
                    ok_count: r.get(11)?,
                    attempts: r.get(12)?,
                    tcp_ms: r.get(13)?,
                    tls_ms: r.get(14)?,
                    ws_ms: r.get(15)?,
                    inner_ms: r.get(16)?,
                    http_status: r.get(17)?,
                    error: r.get(18)?,
                    rank: r.get(19)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn log_monitor(
        &self,
        created_at: &str,
        kind: &str,
        detail: &str,
        degraded: bool,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO monitor_log(created_at, kind, detail, degraded)
                 VALUES(?1, ?2, ?3, ?4)",
                params![created_at, kind, detail, i64::from(degraded)],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn monitor_logs(&self, limit: usize) -> Result<Vec<(String, String, String, bool)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT created_at, kind, detail, degraded FROM monitor_log
                 ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? != 0))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn history(&self) -> Result<(HistorySeries, HistorySeries), String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.started_at, MIN(e.tcp_median_ms)
                 FROM runs r JOIN entry_results e ON e.run_id = r.id
                 WHERE r.kind = 'entry' AND e.tcp_median_ms IS NOT NULL
                 GROUP BY r.id ORDER BY r.id DESC LIMIT 60",
            )
            .map_err(|e| e.to_string())?;
        let mut entry: HistorySeries = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entry.reverse();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.started_at, MIN(c.est_total_ms)
                 FROM runs r JOIN combinations c ON c.run_id = r.id
                 WHERE r.kind = 'combine'
                 GROUP BY r.id ORDER BY r.id DESC LIMIT 60",
            )
            .map_err(|e| e.to_string())?;
        let mut combine: HistorySeries = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        combine.reverse();
        Ok((entry, combine))
    }

    fn insert_entry_run(
        &mut self,
        started_at: &str,
        finished_at: &str,
        network_label: &str,
        params_json: &str,
        status: &str,
        rows: &[EntryResultRow],
    ) -> Result<i64, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO runs(kind, started_at, finished_at, network_label, params_json, status)
             VALUES('entry', ?1, ?2, ?3, ?4, ?5)",
            params![started_at, finished_at, network_label, params_json, status],
        )
        .map_err(|e| e.to_string())?;
        let run_id = tx.last_insert_rowid();
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO entry_results
                     (run_id, ip, port, tcp_median_ms, tcp_p95_ms, tls_ms, download_mbps, colo, score, rank, error, http_ok, ws_ok, ws_error)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                )
                .map_err(|e| e.to_string())?;
            for row in rows {
                stmt.execute(params![
                    run_id,
                    row.ip,
                    row.port,
                    row.tcp_median_ms,
                    row.tcp_p95_ms,
                    row.tls_ms,
                    row.download_mbps,
                    row.colo,
                    row.score,
                    row.rank,
                    row.error,
                    i64::from(row.http_ok),
                    row.ws_ok.map(i64::from),
                    row.ws_error
                ])
                .map_err(|e| e.to_string())?;
                let result_id = tx.last_insert_rowid();
                for (seq, (latency, ok, error)) in row.samples.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO probe_samples(result_id, seq, latency_ms, ok, error)
                         VALUES(?1, ?2, ?3, ?4, ?5)",
                        params![result_id, seq as i64, latency, i64::from(*ok), error],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(run_id)
    }
}

/// Default DB location: next to the executable; fall back to current dir.
pub fn default_db_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // During `cargo run` the exe lives in target/debug; keep the db
            // in the working directory then, so dev runs don't scatter files.
            let in_target = dir.components().any(|c| c.as_os_str() == "target");
            if !in_target {
                return dir.join("routeforgers.db");
            }
        }
    }
    PathBuf::from("routeforgers.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_creates_schema_and_sets_version() {
        let db = DbHandle::open_in_memory().unwrap();
        assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.count_runs().unwrap(), 0);
        assert_eq!(db.latest_run().unwrap(), None);
    }

    #[test]
    fn e2e_run_roundtrip() {
        let db = DbHandle::open_in_memory().unwrap();
        assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
        let row = E2eResultRow {
            entry_ip: "192.0.2.1".into(),
            entry_port: 443,
            colo: Some("HKG".into()),
            proxyip: Some("proxyip.sg.example.net:443".into()),
            proxy_country: Some("SG".into()),
            phase: 1,
            target_host: "www.google.com".into(),
            median_ms: Some(1590.0),
            steady_median_ms: Some(216.0),
            steady_p95_ms: Some(240.0),
            p95_ms: Some(240.0),
            ok_count: 3,
            attempts: 3,
            tcp_ms: Some(50.0),
            tls_ms: Some(60.0),
            ws_ms: Some(55.0),
            inner_ms: Some(90.0),
            http_status: Some(200),
            error: None,
            rank: 1,
        };
        db.insert_e2e_run(
            "2026-12-26 13:00:00 UTC".into(),
            "2026-12-26 13:01:00 UTC".into(),
            "".into(),
            "{}".into(),
            "done".into(),
            vec![row],
        )
        .unwrap();
        let rows = db.latest_e2e_results(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].median_ms, Some(1590.0));
        assert_eq!(rows[0].steady_median_ms, Some(216.0));
        assert_eq!(rows[0].proxy_country.as_deref(), Some("SG"));
    }

    #[test]
    fn settings_roundtrip_and_overwrite() {
        let db = DbHandle::open_in_memory().unwrap();
        assert_eq!(db.get_setting("concurrency").unwrap(), None);
        assert_eq!(db.get_setting_or("concurrency", "200"), "200");
        db.set_setting("concurrency", "128").unwrap();
        assert_eq!(db.get_setting_or("concurrency", "200"), "128");
        // Async save is processed by the actor in order; a following
        // blocking read observes it.
        db.save_settings_async(vec![("concurrency".into(), "256".into())]);
        assert_eq!(db.get_setting_or("concurrency", "200"), "256");
    }

    #[test]
    fn batch_insert_entry_run() {
        let db = DbHandle::open_in_memory().unwrap();
        let rows = vec![
            EntryResultRow {
                ip: "192.0.2.1".into(),
                port: 443,
                tcp_median_ms: Some(42.0),
                tcp_p95_ms: Some(55.0),
                tls_ms: Some(80.0),
                download_mbps: Some(30.0),
                colo: Some("NRT".into()),
                score: Some(88.0),
                rank: Some(1),
                error: None,
                http_ok: true,
                ws_ok: Some(true),
                ws_error: None,
                samples: vec![(Some(40.0), true, None), (Some(44.0), true, None)],
            },
            EntryResultRow {
                ip: "192.0.2.2".into(),
                port: 443,
                tcp_median_ms: Some(60.0),
                tcp_p95_ms: None,
                tls_ms: None,
                download_mbps: None,
                colo: Some("SIN".into()),
                score: Some(75.0),
                rank: Some(2),
                error: Some("tls:timeout".into()),
                http_ok: false,
                ws_ok: None,
                ws_error: None,
                samples: vec![(Some(60.0), true, None)],
            },
        ];
        let run_id = db
            .insert_entry_run(
                "2026-12-26 13:30:00".into(),
                "2026-12-26 13:31:00".into(),
                "test".into(),
                "{}".into(),
                "done".into(),
                rows,
            )
            .unwrap();
        assert!(run_id > 0);
        let latest = db.latest_run().unwrap().unwrap();
        assert_eq!(latest.kind, "entry");
        assert_eq!(latest.best_tcp_median_ms, Some(42.0));
        assert_eq!(latest.best_tcp_p95_ms, Some(55.0));
        let results = db.latest_entry_results(10).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].ip, "192.0.2.1");
    }

    #[test]
    fn batch_insert_exit_run_with_targets() {
        let db = DbHandle::open_in_memory().unwrap();
        let rows = vec![ExitResultRow {
            host: "proxyip.sg.example.net".into(),
            port: 443,
            label: "SG".into(),
            country: Some("SG".into()),
            exit_ip: Some("203.0.113.7".into()),
            colo: Some("SIN".into()),
            tcp_median_ms: Some(60.0),
            tcp_p95_ms: Some(80.0),
            score: Some(82.0),
            rank: Some(1),
            error: None,
            targets: vec![
                ("claude.ai".into(), Some(150.0), Some(180.0), 3, 3, None),
                (
                    "github.com".into(),
                    None,
                    None,
                    0,
                    3,
                    Some("tls:timeout".into()),
                ),
            ],
        }];
        db.insert_exit_run(
            "2026-12-26 15:00:00".into(),
            "2026-12-26 15:01:00".into(),
            "test".into(),
            "{}".into(),
            "done".into(),
            rows,
        )
        .unwrap();
        let got = db.latest_exit_results(10).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].country.as_deref(), Some("SG"));
        assert_eq!(got[0].targets.len(), 2);
        assert_eq!(got[0].targets[0].1, Some(150.0));
        // Status-bar latest run stays entry-only.
        assert_eq!(db.latest_run().unwrap(), None);
    }

    #[test]
    fn source_cache_roundtrip() {
        let db = DbHandle::open_in_memory().unwrap();
        assert_eq!(db.get_source_cache("x").unwrap(), None);
        db.put_source_cache("x", "2026-12-26 00:00:00 UTC", "104.16.0.0/13\n")
            .unwrap();
        let (at, content) = db.get_source_cache("x").unwrap().unwrap();
        assert_eq!(at, "2026-12-26 00:00:00 UTC");
        assert!(content.contains("104.16.0.0/13"));
        db.put_source_cache("x", "2026-12-27 00:00:00 UTC", "172.64.0.0/13\n")
            .unwrap();
        assert!(db
            .get_source_cache("x")
            .unwrap()
            .unwrap()
            .1
            .contains("172.64"));
    }
}
