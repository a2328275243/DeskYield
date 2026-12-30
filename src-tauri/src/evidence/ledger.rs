//! Local creation ledger. The frontend can select existing row IDs. There is
//! intentionally no API for adding arbitrary paths or claiming ownership.
mod distributions;
use super::{
    LiveInfo, Origin, Proof,
    guard::{self, Stamp},
    keys,
    projects::{Basis, Projects},
    receipts,
};
#[cfg(test)]
use crate::model::now_ms;
use crate::{model::DyResult, storage::Store};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Keep,
    Reopen,
    Hold,
    Restore,
    Purge,
    Forget,
}
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Status {
    New,
    Kept,
    Held,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Item {
    proof: Proof,
    basis: Basis,
    stamp: Stamp,
    status: Status,
    location: String,
    kind: String,
    title: String,
}
#[derive(Clone)]
struct Pending {
    proof: Proof,
    received: Instant,
    basis: Basis,
}

pub struct Audit {
    #[cfg(windows)]
    capture: super::win::Capture,
    #[cfg(not(windows))]
    platform: LiveInfo,
    pending: BTreeMap<String, Pending>,
    resolver: Projects,
    revision: u64,
    count: u64,
    warning: Option<String>,
    last_slice: Instant,
    #[cfg(windows)]
    watched: Instant,
    #[cfg(windows)]
    tools: super::trace::ToolTracker,
}
fn fail(e: rusqlite::Error) -> String {
    format!("storage|{e}")
}
fn key_of(p: &Proof) -> String {
    if p.path.starts_with("REL\\") {
        // Separate keys of the same relative spelling, even across PID reuse.
        return format!(
            "rel/{:?}/{}/{:?}/{}",
            p.lineage,
            p.at,
            p.registry_event,
            p.path.to_lowercase()
        );
    }
    if cfg!(windows) {
        p.path.to_lowercase()
    } else {
        p.path.clone()
    }
}

fn component(p: &Proof) -> (String, String) {
    let raw = p.path.replace('\\', "/");
    let parts: Vec<_> = raw.split('/').collect();
    let leaf = parts.last().copied().unwrap_or("");
    let lower = raw.to_lowercase();
    if p.origin == Origin::KernelKey {
        let kind = if lower.contains("/currentversion/uninstall/") {
            "app"
        } else {
            "registry"
        };
        return (kind.into(), leaf.into());
    }
    if let Some(i) = parts
        .iter()
        .rposition(|s| s.eq_ignore_ascii_case("node_modules"))
        && let Some(name) = parts.get(i + 1).filter(|n| !n.starts_with('.'))
    {
        let label = if name.starts_with('@') && parts.len() > i + 2 {
            format!("{name}/{}", parts[i + 2])
        } else {
            name.to_string()
        };
        if parts.len() > i + 2 {
            return ("package".into(), format!("npm · {label}"));
        }
    }
    if let Some(folder) = parts.iter().find_map(|n| n.strip_suffix(".dist-info")) {
        return ("package".into(), format!("Python · {folder}"));
    }
    if let Some(i) = parts
        .iter()
        .rposition(|s| s.eq_ignore_ascii_case("site-packages"))
        && let Some(name) = parts.get(i + 1)
    {
        return ("package".into(), format!("Python · {name}"));
    }
    if [
        "/_cacache/",
        "/.cache/",
        "/npm-cache/",
        "/__pycache__/",
        "/cache/",
        "/.pytest_cache/",
        "/.next/cache/",
    ]
    .iter()
    .any(|part| lower.contains(part))
    {
        return ("cache".into(), leaf.into());
    }
    if [
        ".exe",
        ".msi",
        ".whl",
        ".dmg",
        ".appimage",
        ".deb",
        ".pkg",
        ".jar",
    ]
    .iter()
    .any(|s| lower.ends_with(s))
    {
        return ("tool".into(), leaf.into());
    }
    if [".zip", ".tar.gz", ".7z", ".tgz", ".tar", ".xz"]
        .iter()
        .any(|s| lower.ends_with(s))
    {
        return ("archive".into(), leaf.into());
    }
    ("file".into(), leaf.into())
}

fn encode(item: &Item) -> DyResult<String> {
    serde_json::to_string(item).map_err(|_| "invalidStorage".to_owned())
}
fn decode(data: &str) -> DyResult<Item> {
    serde_json::from_str(data).map_err(|_| "invalidStorage".into())
}
fn supported(p: &Proof) -> bool {
    if p.at == 0 || p.path.is_empty() || p.path.len() > 8192 || p.path.chars().any(char::is_control)
    {
        return false;
    }
    match p.origin {
        Origin::KernelFile | Origin::KernelKey | Origin::KernelValue => {
            matches!(
                p.agent.as_str(),
                "Codex"
                    | "Claude Code"
                    | "OpenCode"
                    | "Gemini CLI"
                    | "Cursor Agent"
                    | "Qwen Code"
                    | "Qoder CLI"
                    | "Kimi Code"
                    | "TRAE CLI"
                    | "CodeBuddy"
                    | "DeepSeek Harness"
                    | "iFlow CLI"
            ) && p.root_pid.is_some()
                && p.pid.is_some()
                && p.lineage.first().map(|x| x.0) == p.root_pid
                && p.lineage.last().map(|x| x.0) == p.pid
                && p.lineage.iter().all(|p| p.1 != 0)
                && p.lineage.windows(2).all(|w| w[0].1 <= w[1].1)
        }
        Origin::CodexPatch => p.agent == "Codex" && p.project.is_some(),
        Origin::ClaudeWrite => p.agent == "Claude Code" && p.project.is_some(),
    }
}

fn stamp(p: &Proof, location: &str) -> DyResult<Stamp> {
    if p.origin == Origin::KernelKey {
        keys::inspect(p, location)
    } else {
        guard::inspect(Path::new(location))
    }
}

/// Reject overwrites: Windows event 30 is also observed on CREATE_ALWAYS.
/// Creation times alone are never evidence. Here they can only invalidate an
/// already proven event. No fallback to last modification time.
fn matches_birth(p: &Proof, s: &Stamp) -> bool {
    match p.origin {
        Origin::KernelFile => s.created != 0 && s.created.abs_diff(p.at) <= 25,
        Origin::KernelKey => true,
        Origin::KernelValue => false,
        Origin::CodexPatch | Origin::ClaudeWrite => {
            s.created != 0 && s.created.abs_diff(p.at) <= 30_000
        }
    }
}

fn stable(item: &Item) -> bool {
    stamp(&item.proof, &item.location).is_ok_and(|v| v == item.stamp)
}
/// A crash between a successful rename and the SQLite update must not hide
/// the undo path. Never perform filesystem operations during recovery.
fn reconcile(db: &Store) -> DyResult<()> {
    let mut stmt = db
        .conn
        .prepare(
            "SELECT m.id,m.target,m.holding,r.record FROM moving m JOIN receipts r ON m.id=r.id",
        )
        .map_err(fail)?;
    let moves = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(fail)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(fail)?;
    drop(stmt);
    for (id, target, holding, record) in moves {
        let mut item = decode(&record)?;
        if !stable(&item)
            && let Ok(target_stamp) = stamp(&item.proof, &target)
        {
            if item.stamp.identity != target_stamp.identity
                || item.stamp.length != target_stamp.length
                || target_stamp.protected
            {
                continue;
            }
            if item.proof.origin != Origin::KernelKey && item.stamp != target_stamp {
                continue;
            }
            item.status = if holding { Status::Held } else { Status::New };
            item.location = target;
            item.stamp = target_stamp;
            db.conn
                .execute(
                    "UPDATE receipts SET record=?1 WHERE id=?2",
                    params![encode(&item)?, id],
                )
                .map_err(fail)?;
        }
        if stable(&item) {
            db.conn
                .execute("DELETE FROM moving WHERE id=?1", [id])
                .map_err(fail)?;
        }
    }
    Ok(())
}

fn representation(id: i64, item: &Item) -> Value {
    let p = &item.proof;
    let registry = p.origin == Origin::KernelKey;
    let relative = registry && p.path.starts_with("REL\\");
    json!({"id":id,"path":p.path,"location":item.location,"title":item.title,"kind":item.kind,"agent":p.agent,
        "at":p.at,"pid":p.pid,"rootPid":p.root_pid,"chain":p.chain,"project":p.project,"basis":item.basis,"context":p.context,
        "origin":p.origin,"length":item.stamp.length,"allocation":item.stamp.allocation,
        "protected":item.stamp.protected,"state":item.status,"registry":registry,
        "partial":registry && (relative||item.stamp.protected),"relative":relative})
}

impl Audit {
    pub fn capturing(&self) -> bool {
        #[cfg(windows)]
        {
            self.capture.info.status == "starting"
                || self.capture.info.status == "on"
                || !self.pending.is_empty()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    pub fn new(db: &Store) -> DyResult<Self> {
        reconcile(db)?;
        let count = db
            .conn
            .query_row("SELECT count(*) FROM receipts", [], |r| r.get(0))
            .map_err(fail)?;
        let mut state = Self {
            #[cfg(windows)]
            capture: Default::default(),
            #[cfg(not(windows))]
            platform: Default::default(),
            pending: BTreeMap::new(),
            resolver: Default::default(),
            revision: 0,
            count,
            warning: None,
            last_slice: Instant::now(),
            #[cfg(windows)]
            watched: Instant::now(),
            #[cfg(windows)]
            tools: Default::default(),
        };
        state.info_mut().status = "off".into();
        Ok(state)
    }
    fn info_mut(&mut self) -> &mut LiveInfo {
        #[cfg(windows)]
        {
            &mut self.capture.info
        }
        #[cfg(not(windows))]
        {
            &mut self.platform
        }
    }
    pub fn status(&self) -> Value {
        #[cfg(windows)]
        let info = &self.capture.info;
        #[cfg(not(windows))]
        let info = &self.platform;
        json!({"live":info,"count":self.count,"revision":self.revision,"pending":self.pending.len(),"warning":self.warning})
    }
    pub fn toggle(&mut self, enabled: bool) -> DyResult<()> {
        #[cfg(windows)]
        {
            if enabled {
                self.warning = None;
                self.resolver = Projects::default();
                self.capture.start(true)?;
            } else {
                self.capture.stop();
                self.tools = Default::default();
                self.resolver = Projects::default();
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = enabled;
            Err("unsupported".into())
        }
    }
    pub fn flush_pending(&mut self, db: &Store) {
        let pending = std::mem::take(&mut self.pending);
        let mut rows = pending
            .into_values()
            .map(|entry| (entry.proof, entry.basis))
            .peekable();
        while rows.peek().is_some() {
            if let Err(err) = self.batch(db, rows.by_ref().take(128)) {
                self.warning = Some(err);
                break;
            }
        }
    }
    pub fn import(&mut self, db: &mut Store, path: &Path) -> DyResult<Value> {
        let proofs = receipts::read(path)?;
        let mut accepted = 0usize;
        for group in proofs.chunks(128) {
            accepted += self.batch(db, group.iter().cloned().map(|p| (p, Basis::Session)))?;
        }
        Ok(json!({"count":accepted}))
    }
    fn batch(&mut self, db: &Store, rows: impl Iterator<Item = (Proof, Basis)>) -> DyResult<usize> {
        let before = (self.count, self.revision);
        let tx = db.conn.unchecked_transaction().map_err(fail)?;
        let result = (|| {
            let mut total = 0;
            for (proof, basis) in rows {
                if self.store_one(db, proof, basis)? {
                    total += 1
                }
            }
            tx.commit().map_err(fail)?;
            Ok(total)
        })();
        if result.is_err() {
            (self.count, self.revision) = before
        }
        result
    }
    fn store_one(&mut self, db: &Store, p: Proof, basis: Basis) -> DyResult<bool> {
        if !supported(&p) || p.origin == Origin::KernelValue {
            return Ok(false);
        }
        let Ok(meta) = stamp(&p, &p.path) else {
            return Ok(false);
        };
        if matches!(p.origin, Origin::ClaudeWrite | Origin::CodexPatch)
            && p.verified_file.as_ref() != Some(&meta)
        {
            return Ok(false);
        }
        if !matches_birth(&p, &meta) {
            return Ok(false);
        }
        let key = key_of(&p);
        let found: Option<(i64, String)> = db
            .conn
            .query_row(
                "SELECT id,record FROM receipts WHERE path_key=?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(fail)?;
        let (kind, title) = component(&p);
        let item = Item {
            location: p.path.clone(),
            proof: p,
            basis,
            stamp: meta,
            status: Status::New,
            kind,
            title,
        };
        if let Some((_id, raw)) = found {
            let old = decode(&raw)?;
            if old.status == Status::Held || old.stamp == item.stamp {
                return Ok(false);
            }
            // Assign a new ID on replacement so an old open confirmation cannot act on it.
            db.conn
                .execute(
                    "INSERT OR REPLACE INTO receipts(path_key,record) VALUES(?1,?2)",
                    params![key, encode(&item)?],
                )
                .map_err(fail)?;
        } else {
            db.conn
                .execute(
                    "INSERT INTO receipts(path_key,record) VALUES(?1,?2)",
                    params![key, encode(&item)?],
                )
                .map_err(fail)?;
            self.count += 1;
        }
        self.revision += 1;
        Ok(true)
    }

    fn receive(&mut self, mut p: Proof) {
        if !supported(&p) {
            return;
        }
        #[cfg(windows)]
        if matches!(p.origin, Origin::KernelKey | Origin::KernelValue) {
            p.path = keys::short_hive(&p.path);
        }
        let lookup = match (p.origin, p.registry_event) {
            (Origin::KernelKey | Origin::KernelValue, Some(seq)) => {
                format!("key/{:?}/{seq}", p.lineage)
            }
            _ => format!("{:?}/{}", p.lineage, p.path.to_lowercase()),
        };
        if p.origin == Origin::KernelValue {
            if let Some(entry) = self.pending.get_mut(&lookup)
                && entry.proof.origin == Origin::KernelKey
                && p.registry_event.is_some()
                && p.at == entry.proof.at
                && p.agent == entry.proof.agent
                && keys::compatible_name(&entry.proof.path, &p.path)
            {
                if entry.proof.path.starts_with("REL\\") && !p.path.starts_with("REL\\") {
                    entry.proof.path = p.path;
                }
                for v in p.values {
                    entry.proof.values.retain(|i| i.tag != v.tag);
                    if entry.proof.values.len() < 4096 {
                        entry.proof.values.push(v)
                    }
                }
                entry.received = Instant::now();
            }
            return;
        }
        if self.pending.len() >= 32_768 {
            self.warning = Some("captureBacklog".into());
            return;
        }
        let basis = self.resolver.bind(&mut p);
        self.pending.entry(lookup).or_insert(Pending {
            proof: p,
            received: Instant::now(),
            basis,
        });
    }
    pub fn tick(&mut self, db: &mut Store) {
        #[cfg(windows)]
        let events = self.capture.drain();
        #[cfg(not(windows))]
        let events = Vec::<Proof>::new();
        #[cfg(windows)]
        if self.capture.info.status == "on" && self.watched.elapsed() >= Duration::from_secs(2) {
            self.watched = Instant::now();
            self.resolver.remember(self.tools.scan());
        }
        for event in events {
            self.receive(event)
        }
        if self.pending.is_empty() || self.last_slice.elapsed() < Duration::from_millis(180) {
            return;
        }
        self.last_slice = Instant::now();
        let keys: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, r)| r.received.elapsed() >= Duration::from_millis(1800))
            .map(|(key, _)| key.clone())
            .take(120)
            .collect();
        if !keys.is_empty() {
            let batch: Vec<_> = keys
                .into_iter()
                .filter_map(|key| self.pending.remove(&key))
                .map(|entry| (entry.proof, entry.basis))
                .collect();
            if let Err(e) = self.batch(db, batch.into_iter()) {
                self.warning = Some(e)
            }
        }
    }

    pub fn rows(&mut self, db: &mut Store) -> DyResult<Value> {
        self.page(db, i64::MAX)
    }

    // Cap both filesystem revalidation and IPC allocation per request. Seek
    // by immutable row ID so inserts while viewing do not shift older pages.
    pub fn page(&self, db: &Store, before: i64) -> DyResult<Value> {
        if before <= 0 {
            return Err("invalidSelection".into());
        }
        const PAGE: usize = 256;
        let mut stmt = db
            .conn
            .prepare("SELECT id,record FROM receipts WHERE id<?1 ORDER BY id DESC LIMIT ?2")
            .map_err(fail)?;
        let mut verified = vec![];
        let entries = stmt
            .query_map(params![before, (PAGE + 1) as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(fail)?;
        let mut excluded = 0u64;
        let mut next_before = None;
        let mut last = before;
        for (n, entry) in entries.enumerate() {
            if n == PAGE {
                next_before = Some(last);
                break;
            }
            let (id, raw) = entry.map_err(fail)?;
            last = id;
            let item = decode(&raw)?;
            if !supported(&item.proof) || !stable(&item) {
                excluded += 1;
                continue;
            }
            verified.push((id, item));
        }
        let result = distributions::display(&verified);
        Ok(
            json!({"items":result,"excluded":excluded,"revision":self.revision,"nextBefore":next_before}),
        )
    }

    pub fn decide(&mut self, db: &mut Store, ids: Vec<i64>, action: Decision) -> DyResult<Value> {
        if ids.is_empty()
            || ids.len() > 1000
            || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err("invalidSelection".into());
        }
        let mut batch = vec![];
        for id in ids {
            let raw: String = db
                .conn
                .query_row("SELECT record FROM receipts WHERE id=?1", [id], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(fail)?
                .ok_or("missingArtifact")?;
            let item = decode(&raw)?;
            if !supported(&item.proof) || !stable(&item) {
                return Err("changedArtifact".into());
            }
            let allowed = match action {
                Decision::Keep => item.status == Status::New,
                Decision::Reopen => item.status == Status::Kept,
                Decision::Hold => item.status == Status::New && !item.stamp.protected,
                Decision::Restore | Decision::Purge => {
                    item.status == Status::Held && !item.stamp.protected
                }
                Decision::Forget => item.status != Status::Held,
            };
            if !allowed {
                return Err("protected".into());
            }
            batch.push((id, item));
        }
        let mut count = 0u64;
        let mut bytes = 0u64;
        for (id, mut item) in batch {
            let len = item.stamp.allocation;
            if let Err(e) = self.apply(db, id, &mut item, action) {
                if count == 0 {
                    return Err(e);
                }
                return Ok(json!({"count":count,"bytes":bytes,"error":e}));
            }
            count += 1;
            bytes += len;
            self.revision += 1;
        }
        Ok(json!({"count":count,"bytes":bytes}))
    }

    fn apply(
        &mut self,
        db: &mut Store,
        id: i64,
        item: &mut Item,
        action: Decision,
    ) -> DyResult<()> {
        let key = item.proof.origin == Origin::KernelKey;
        match action {
            Decision::Keep => item.status = Status::Kept,
            Decision::Reopen => item.status = Status::New,
            Decision::Forget => {}
            Decision::Hold | Decision::Restore | Decision::Purge => {
                let target = match action {
                    Decision::Restore => Some(item.proof.path.clone()),
                    Decision::Hold if key => Some(keys::held(&item.proof.path, id)?),
                    Decision::Hold => Some(
                        guard::held_path(Path::new(&item.proof.path), id, &item.stamp)?
                            .to_str()
                            .ok_or("unsafePath")?
                            .to_owned(),
                    ),
                    _ => None,
                };
                if let Some(dest) = target.as_deref() {
                    db.conn
                        .execute(
                            "INSERT OR REPLACE INTO moving(id,target,holding) VALUES(?1,?2,?3)",
                            params![id, dest, action == Decision::Hold],
                        )
                        .map_err(fail)?;
                }
                if key {
                    item.stamp =
                        keys::change(&item.proof, &item.location, target.as_deref(), &item.stamp)?;
                } else {
                    let src = Path::new(&item.location);
                    let held = guard::held_path(Path::new(&item.proof.path), id, &item.stamp)?;
                    if item.status == Status::Held && src != held {
                        return Err("unsafePath".into());
                    }
                    guard::change(src, target.as_deref().map(Path::new), &item.stamp)?;
                }
                if let Some(t) = target {
                    item.location = t;
                    item.status = if action == Decision::Hold {
                        Status::Held
                    } else {
                        Status::New
                    };
                }
            }
        }
        let tx = db.conn.transaction().map_err(fail)?;
        let removed = matches!(action, Decision::Purge | Decision::Forget);
        if removed {
            tx.execute("DELETE FROM receipts WHERE id=?1", [id])
                .map_err(fail)?;
        } else {
            tx.execute(
                "UPDATE receipts SET record=?1 WHERE id=?2",
                params![encode(item)?, id],
            )
            .map_err(fail)?;
        }
        tx.execute("DELETE FROM moving WHERE id=?1", [id])
            .map_err(fail)?;
        tx.commit().map_err(fail)?;
        if removed {
            self.count = self.count.saturating_sub(1);
        }
        Ok(())
    }

    pub fn reveal(&self, db: &Store, id: i64) -> DyResult<PathBuf> {
        let raw: String = db
            .conn
            .query_row("SELECT record FROM receipts WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .map_err(fail)?;
        let item = decode(&raw)?;
        if item.proof.origin == Origin::KernelKey || !stable(&item) {
            return Err("unsafePath".into());
        }
        Path::new(&item.location)
            .parent()
            .map(Path::to_path_buf)
            .ok_or("unsafePath".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn proof(p: &Path, at: u64) -> Proof {
        Proof {
            origin: Origin::KernelFile,
            at,
            agent: "Codex".into(),
            root_pid: Some(51),
            pid: Some(54),
            chain: "codex.exe → python.exe".into(),
            path: p.to_string_lossy().into_owned(),
            registry_event: None,
            verified_file: None,
            project: None,
            lineage: vec![(51, 7), (54, 8)],
            values: vec![],
            context: Default::default(),
        }
    }
    #[test]
    fn strict_ledger_only_includes_owned_new_file_and_never_directory_peers() {
        let d = tempfile::tempdir().unwrap();
        let mut db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        let owned = d.path().join("owned.py");
        let other = d.path().join("untouched.txt");
        std::fs::write(&owned, "agent").unwrap();
        std::fs::write(&other, "human").unwrap();
        let birth = guard::inspect(&owned).unwrap().created;
        let record = proof(&owned, birth);
        let mut bad = proof(&other, birth);
        bad.lineage.clear();
        assert!(!a.store_one(&db, bad, Basis::Unknown).unwrap());
        assert!(
            !a.store_one(&db, proof(&other, birth + 2764), Basis::Unknown)
                .unwrap()
        );
        assert!(a.store_one(&db, record.clone(), Basis::Unknown).unwrap());
        assert!(!a.store_one(&db, record, Basis::Unknown).unwrap());
        let data = a.rows(&mut db).unwrap();
        assert_eq!(data["items"].as_array().unwrap().len(), 1);
        assert!(!data.to_string().contains("untouched"));
        let id = data["items"][0]["id"].as_i64().unwrap();
        assert!(a.decide(&mut db, vec![id], Decision::Purge).is_err());
        a.decide(&mut db, vec![id], Decision::Keep).unwrap();
        assert!(a.decide(&mut db, vec![id], Decision::Hold).is_err());
        a.decide(&mut db, vec![id], Decision::Reopen).unwrap();
        a.decide(&mut db, vec![id], Decision::Hold).unwrap();
        assert!(!owned.exists() && other.exists());
        a.decide(&mut db, vec![id], Decision::Restore).unwrap();
        std::fs::write(&owned, "now changed").unwrap();
        assert!(
            a.rows(&mut db).unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(a.decide(&mut db, vec![id], Decision::Hold).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "human");
    }
    #[test]
    fn delayed_import_rejects_a_changed_or_replaced_file() {
        let d = tempfile::tempdir().unwrap();
        let db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let path = d.path().join("item");
        std::fs::write(&path, b"original").unwrap();
        let original = guard::inspect(&path).unwrap();
        let mut p = proof(&path, original.created);
        p.origin = Origin::CodexPatch;
        p.project = Some(d.path().display().to_string());
        p.verified_file = Some(original.clone());
        std::fs::rename(&path, d.path().join("saved")).unwrap();
        std::fs::write(&path, b"original").unwrap();
        assert_ne!(guard::inspect(&path).unwrap().identity, original.identity);
        assert!(guard::checked_reader(&path, &original).is_none());
        assert!(!audit.store_one(&db, p.clone(), Basis::Session).unwrap());
        p.verified_file = Some(guard::inspect(&path).unwrap());
        std::fs::write(&path, b"someone else's update").unwrap();
        assert!(!audit.store_one(&db, p, Basis::Session).unwrap());
        assert_eq!(audit.count, 0);
    }
    #[test]
    fn distribution_metadata_never_adds_neighbors_or_other_sessions() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site-packages");
        let meta = root.join("demo-1.0.dist-info");
        std::fs::create_dir_all(&meta).unwrap();
        let record = meta.join("RECORD");
        let module = root.join("demo.py");
        let personal = root.join("human.txt");
        let other = root.join("other.py");
        for file in [&module, &personal, &other] {
            std::fs::write(file, "data").unwrap()
        }
        std::fs::write(
            &record,
            "demo-1.0.dist-info/RECORD,,\ndemo.py,,4\nhuman.txt,,4\nother.py,,4\n",
        )
        .unwrap();
        let mut db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        for file in [&record, &module, &other] {
            let mut p = proof(file, guard::inspect(file).unwrap().created);
            if file == &other {
                p.context.session_id = Some("another-session-0001".into());
            }
            assert!(audit.store_one(&db, p, Basis::Unknown).unwrap());
        }
        let view = audit.rows(&mut db).unwrap();
        assert_eq!(view["items"].as_array().unwrap().len(), 3);
        assert!(!view.to_string().contains("human.txt"));
        assert!(view["items"][0]["manifest"].is_null());
        for i in [1, 2] {
            assert_eq!(view["items"][i]["manifest"]["members"], 4);
            assert_eq!(view["items"][i]["manifest"]["id"], 1);
        }
        std::fs::write(record, "changed\n").unwrap();
        let next = audit.rows(&mut db).unwrap();
        assert!(
            next["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["manifest"].is_null())
        );
        assert_eq!(std::fs::read_to_string(personal).unwrap(), "data");
    }
    #[test]
    fn page_bound_and_stable_cursor_during_insert() {
        let mut db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let batch = (0..270).map(|i| {
            let mut p = proof(Path::new(&format!("REL\\Software\\Test-{i}")), now_ms());
            p.origin = Origin::KernelKey;
            (p, Basis::Unknown)
        });
        assert_eq!(audit.batch(&db, batch).unwrap(), 270);
        let first = audit.rows(&mut db).unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 256);
        let mut p = proof(Path::new("REL\\Software\\Later"), now_ms());
        p.origin = Origin::KernelKey;
        audit.store_one(&db, p, Basis::Unknown).unwrap();
        let older = audit
            .page(&db, first["nextBefore"].as_i64().unwrap())
            .unwrap();
        assert_eq!(older["items"].as_array().unwrap().len(), 14);
        assert!(older["nextBefore"].is_null());
        assert_eq!(older["items"][0]["id"], 14);
    }
    #[test]
    fn destination_is_not_a_project() {
        let mut resolver = Projects::default();
        let mut p = proof(Path::new("global-tools"), now_ms());
        p.lineage = vec![(51, 7)];
        assert_eq!(resolver.bind(&mut p), Basis::Unknown);
        assert!(p.project.is_none());
    }
    #[test]
    fn recover_moved_file_after_interrupted_database_write() {
        let d = tempfile::tempdir().unwrap();
        let mut db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let path = d.path().join("safe.txt");
        std::fs::write(&path, "recovery").unwrap();
        let s = guard::inspect(&path).unwrap();
        assert!(
            audit
                .store_one(&db, proof(&path, s.created), Basis::Unknown)
                .unwrap()
        );
        let target = guard::held_path(&path, 1, &s).unwrap();
        db.conn
            .execute(
                "INSERT INTO moving VALUES(1,?1,1)",
                [target.to_string_lossy().as_ref()],
            )
            .unwrap();
        guard::change(&path, Some(&target), &s).unwrap();
        let mut restarted = Audit::new(&db).unwrap();
        assert_eq!(
            restarted.rows(&mut db).unwrap()["items"][0]["state"],
            "held"
        );
        restarted
            .decide(&mut db, vec![1], Decision::Restore)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"recovery");
    }
    #[test]
    fn simultaneous_relative_keys_only_accept_own_values() {
        let db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let mut key = proof(Path::new(r"REL\Software\Example"), now_ms());
        key.origin = Origin::KernelKey;
        for n in [1, 2] {
            key.registry_event = Some(n);
            audit.receive(key.clone());
        }
        let mut value = key.clone();
        value.origin = Origin::KernelValue;
        value.values = vec![super::super::ValueStamp {
            tag: "value".into(),
            kind: 4,
            bytes: 4,
        }];
        value.path = r"HKCU\Software\Other".into();
        audit.receive(value.clone());
        value.path = r"HKCU\Software\Example".into();
        value.at += 1;
        audit.receive(value.clone());
        value.at -= 1;
        value.registry_event = Some(3);
        audit.receive(value.clone());
        assert!(audit.pending.values().all(|i| i.proof.values.is_empty()));
        value.registry_event = Some(2);
        audit.receive(value);
        assert_eq!(audit.pending.len(), 2);
        for i in audit.pending.values() {
            if i.proof.registry_event == Some(2) {
                assert_eq!(i.proof.path, r"HKCU\Software\Example");
                assert_eq!(keys::confirmed_bytes(&i.proof), 4);
            } else {
                assert_eq!(i.proof.path, r"REL\Software\Example");
                assert_eq!(keys::confirmed_bytes(&i.proof), 0);
            }
        }
    }
    #[test]
    fn registry_values_do_not_establish_ownership() {
        let mut db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let mut item = proof(Path::new(r"REL\Software\Demo"), now_ms());
        item.origin = Origin::KernelValue;
        assert!(!audit.store_one(&db, item.clone(), Basis::Unknown).unwrap());
        item.origin = Origin::KernelKey;
        assert!(audit.store_one(&db, item, Basis::Unknown).unwrap());
        let r = audit.rows(&mut db).unwrap();
        assert!(r["items"][0]["protected"].as_bool().unwrap());
        assert!(audit.decide(&mut db, vec![1], Decision::Hold).is_err());
    }
}
