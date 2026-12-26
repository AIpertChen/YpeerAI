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

pub const SCHEMA_VERSION: i64 = 1;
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
    /// (latency_ms, ok, error) per attempted TCP sample.
    pub samples: Vec<(Option<f64>, bool, Option<String>)>,
}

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
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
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
                 FROM runs r ORDER BY r.id DESC LIMIT 1",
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
                        colo, score, rank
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
                    samples: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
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
                     (run_id, ip, port, tcp_median_ms, tcp_p95_ms, tls_ms, download_mbps, colo, score, rank)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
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
                    row.rank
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
