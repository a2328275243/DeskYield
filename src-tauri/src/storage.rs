//! Bounded, local history. Never persist process names, paths, arguments or task labels.
use crate::model::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::VecDeque,
    io::{BufWriter, Write},
    path::Path,
    time::Duration,
};

pub struct Store {
    pub(crate) conn: Connection,
    writes: u16,
}

fn fail(err: rusqlite::Error) -> String {
    format!("storage|{err}")
}

fn read_sample(r: &rusqlite::Row<'_>) -> rusqlite::Result<Reading> {
    Ok(Reading {
        at: r.get(0)?,
        cpu: r.get(1)?,
        used_mib: r.get(2)?,
        total_mib: r.get(3)?,
        available_mib: r.get(4)?,
        agent_cpu: r.get(5)?,
        agent_mib: r.get(6)?,
        commit_free_mib: None,
        commit_limit_mib: None,
    })
}

const READ_SAMPLES: &str = "SELECT at,cpu,used,total,available,agent_cpu,agent_mib FROM samples WHERE at BETWEEN ?1 AND ?2 ORDER BY at ASC LIMIT 43500";

/// An independent, read-only SQLite snapshot. Stream the entire day without
/// materializing a second JSON tree or blocking resource control on disk I/O.
pub struct HistoryExport {
    conn: Connection,
    at: u64,
    benchmark: Option<crate::benchmark::Comparison>,
}
impl HistoryExport {
    fn stream(&self, mut out: impl Write) -> DyResult<()> {
        let io = |e: std::io::Error| format!("storage|{e}");
        let serialization = |e: serde_json::Error| format!("storage|{e}");
        write!(
            out,
            "{{\"schema\":2,\"exportedAt\":{},\"readings\":[",
            self.at
        )
        .map_err(io)?;
        let mut stmt = self.conn.prepare(READ_SAMPLES).map_err(fail)?;
        let samples = stmt
            .query_map(
                params![self.at.saturating_sub(86_400_000), self.at],
                read_sample,
            )
            .map_err(fail)?;
        for (n, row) in samples.enumerate() {
            if n > 0 {
                out.write_all(b",").map_err(io)?;
            }
            serde_json::to_writer(&mut out, &row.map_err(fail)?).map_err(serialization)?;
        }
        out.write_all(b"],\"benchmark\":").map_err(io)?;
        serde_json::to_writer(&mut out, &self.benchmark).map_err(serialization)?;
        out.write_all(b"}\n").map_err(io)?;
        out.flush().map_err(io)
    }
    pub fn write_atomic(self, path: &Path) -> DyResult<()> {
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            return Err("jsonOnly".into());
        }
        let folder = path.parent().ok_or("jsonOnly")?;
        let io = |e: std::io::Error| format!("storage|{e}");
        let mut tmp = tempfile::Builder::new()
            .prefix(".deskyield-history-")
            .tempfile_in(folder)
            .map_err(io)?;
        self.stream(BufWriter::new(&mut tmp))?;
        tmp.as_file().sync_all().map_err(io)?;
        tmp.persist(path).map_err(|e| io(e.error))?;
        Ok(())
    }
}

impl Store {
    pub fn history_export(
        &self,
        benchmark: Option<crate::benchmark::Comparison>,
    ) -> DyResult<HistoryExport> {
        let path = self
            .conn
            .path()
            .filter(|s| !s.is_empty())
            .ok_or("invalidStorage")?;
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(fail)?;
        conn.busy_timeout(Duration::from_millis(180))
            .map_err(fail)?;
        conn.execute_batch("PRAGMA query_only=ON; PRAGMA cache_size=-384; BEGIN;")
            .map_err(fail)?;
        // Pin a WAL read snapshot before returning control to the scheduler.
        conn.query_row("SELECT max(at) FROM samples", [], |r| {
            r.get::<_, Option<u64>>(0)
        })
        .map_err(fail)?;
        Ok(HistoryExport {
            conn,
            at: now_ms(),
            benchmark,
        })
    }
    pub fn receipt_store(&self) -> DyResult<Self> {
        if let Some(path) = self.conn.path().filter(|s| !s.is_empty())
            && let Some(parent) = Path::new(path).parent()
        {
            Self::open(&parent.join("evidence"))
        } else {
            Self::memory()
        }
    }
    pub fn open(dir: &Path) -> DyResult<Self> {
        std::fs::create_dir_all(dir).map_err(|e| format!("storage|{e}"))?;
        let conn = Connection::open(dir.join("desk.db")).map_err(fail)?;
        Self::init(conn)
    }

    pub fn memory() -> DyResult<Self> {
        Self::init(Connection::open_in_memory().map_err(fail)?)
    }

    fn init(conn: Connection) -> DyResult<Self> {
        conn.busy_timeout(Duration::from_millis(180))
            .map_err(fail)?;
        conn.execute_batch("
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA secure_delete=ON;
            PRAGMA wal_autocheckpoint=128;
            CREATE TABLE IF NOT EXISTS prefs(k TEXT PRIMARY KEY, v TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS samples(
                at INTEGER PRIMARY KEY, cpu REAL NOT NULL, used INTEGER NOT NULL, total INTEGER NOT NULL,
                available INTEGER NOT NULL, agent_cpu REAL NOT NULL, agent_mib INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS profile(
                id INTEGER PRIMARY KEY, key TEXT NOT NULL, peak INTEGER NOT NULL, ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS by_key ON profile(key, id);
            CREATE TABLE IF NOT EXISTS receipts(
                id INTEGER PRIMARY KEY AUTOINCREMENT, path_key TEXT NOT NULL UNIQUE, record TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS moving(
                id INTEGER PRIMARY KEY, target TEXT NOT NULL, holding INTEGER NOT NULL
            );
            PRAGMA user_version=1;
        ").map_err(fail)?;
        Ok(Self { conn, writes: 0 })
    }

    pub fn load<T: DeserializeOwned>(&self, key: &str) -> DyResult<Option<T>> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT v FROM prefs WHERE k=?1", [key], |r| r.get(0))
            .optional()
            .map_err(fail)?;
        value
            .map(|v| serde_json::from_str(&v).map_err(|_| "invalidStorage".to_string()))
            .transpose()
    }

    pub fn store(&self, key: &str, value: &impl Serialize) -> DyResult<()> {
        let data = serde_json::to_string(value).map_err(|_| "invalidStorage".to_string())?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO prefs(k,v) VALUES (?1,?2)",
                params![key, data],
            )
            .map_err(fail)?;
        Ok(())
    }

    pub fn record_batch(&mut self, rows: &[Reading]) -> DyResult<()> {
        let Some(last) = rows.last() else {
            return Ok(());
        };
        let tx = self.conn.transaction().map_err(fail)?;
        {
            let mut insert = tx
                .prepare_cached("INSERT OR REPLACE INTO samples VALUES (?1,?2,?3,?4,?5,?6,?7)")
                .map_err(fail)?;
            for r in rows {
                insert
                    .execute(params![
                        r.at,
                        r.cpu,
                        r.used_mib,
                        r.total_mib,
                        r.available_mib,
                        r.agent_cpu,
                        r.agent_mib
                    ])
                    .map_err(fail)?;
            }
        }
        if self.writes == 0 {
            tx.execute(
                "DELETE FROM samples WHERE at < ?1 OR at > ?2",
                params![last.at.saturating_sub(86_400_000), last.at],
            )
            .map_err(fail)?;
        }
        tx.commit().map_err(fail)?;
        self.writes = (self.writes + 1) % 5;
        Ok(())
    }
    #[cfg(test)]
    fn record(&mut self, r: &Reading) -> DyResult<()> {
        self.record_batch(std::slice::from_ref(r))
    }

    pub fn readings(&self, seconds: u64) -> DyResult<VecDeque<Reading>> {
        let now = now_ms();
        let mut stmt = self.conn.prepare(READ_SAMPLES).map_err(fail)?;
        stmt.query_map(
            params![now.saturating_sub(seconds * 1000), now],
            read_sample,
        )
        .map_err(fail)?
        .collect::<Result<VecDeque<_>, _>>()
        .map_err(fail)
    }

    pub fn clear(&mut self) -> DyResult<()> {
        let tx = self.conn.transaction().map_err(fail)?;
        tx.execute_batch(
            "DELETE FROM samples; DELETE FROM profile; DELETE FROM prefs WHERE k='benchmark';",
        )
        .map_err(fail)?;
        tx.commit().map_err(fail)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn stream_full_day_without_a_large_json_buffer() {
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open(dir.path()).unwrap();
        let base = now_ms() - 86_400_000;
        for group in 0..144 {
            let rows: Vec<_> = (1..=300)
                .map(|i| Reading {
                    at: base + (group * 300 + i) * 2000,
                    cpu: 17.5,
                    total_mib: 16000,
                    available_mib: 9500,
                    used_mib: 6500,
                    agent_cpu: 5.,
                    agent_mib: 500,
                    ..Default::default()
                })
                .collect();
            db.record_batch(&rows).unwrap();
        }
        let mut meter = crate::overhead::Meter::default();
        let before = meter.measure(&[]).private_mib;
        let path = dir.path().join("day.json");
        let started = Instant::now();
        let export = db.history_export(None).unwrap();
        let setup = started.elapsed().as_secs_f64() * 1e3;
        export.write_atomic(&path).unwrap();
        let after = meter.measure(&[]).private_mib;
        let ms = started.elapsed().as_secs_f64() * 1e3;
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"at\":").count(), 43_200);
        println!(
            "Full-day history 43200 readings, snapshot {setup:.2} ms, total {ms:.2} ms, {} bytes, private before {before:.2} after {after:.2} MiB",
            text.len()
        );
    }
    #[test]
    fn export_survives_concurrent_clear_and_preserves_old_file_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.json");
        let mut db = Store::open(dir.path()).unwrap();
        let at = now_ms();
        db.record_batch(&[
            Reading {
                at: at - 2000,
                cpu: 15.,
                ..Default::default()
            },
            Reading {
                at,
                cpu: 25.,
                ..Default::default()
            },
        ])
        .unwrap();
        let export = db.history_export(None).unwrap();
        db.clear().unwrap();
        assert!(db.readings(60).unwrap().is_empty());
        export.write_atomic(&path).unwrap();
        let old = std::fs::read(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_slice(&old).unwrap();
        assert_eq!(doc["schema"], 2);
        assert_eq!(doc["readings"].as_array().unwrap().len(), 2);
        assert_eq!(doc["readings"][1]["cpu"], 25.);
        assert!(doc["benchmark"].is_null());
        db.conn.execute("INSERT INTO samples(at,cpu,used,total,available,agent_cpu,agent_mib) VALUES(?1,'invalid',1,2,1,0,0)",[at]).unwrap();
        assert!(
            db.history_export(None)
                .unwrap()
                .write_atomic(&path)
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), old);
        assert!(!dir.path().read_dir().unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".deskyield-history-")
        }));
    }
    #[test]
    fn store_round_trip_and_retention() {
        let mut s = Store::memory().unwrap();
        let t = now_ms();
        s.store("settings", &Settings::default()).unwrap();
        s.record(&Reading {
            at: t - 100_000_000,
            ..Reading::default()
        })
        .unwrap();
        s.record(&Reading {
            at: t,
            ..Reading::default()
        })
        .unwrap();
        assert_eq!(s.readings(900).unwrap().len(), 1);
        s.clear().unwrap();
        assert!(s.readings(900).unwrap().is_empty());
        assert!(s.load::<Settings>("settings").unwrap().is_some());
    }
}
