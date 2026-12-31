//! Local creation ledger. The frontend can select existing row IDs. There is
//! intentionally no API for adding arbitrary paths or claiming ownership.
mod accounts;
mod distributions;
use super::{
    LiveInfo, Origin, Proof,
    guard::{self, Stamp},
    keys,
    projects::{Basis, Projects},
};
#[cfg(test)]
use crate::model::now_ms;
use crate::{model::DyResult, storage::Store};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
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
    AcknowledgeMove,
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
    #[serde(default)]
    moved_from: Option<String>,
    #[serde(default)]
    needs_review: bool,
    #[serde(default)]
    shared: bool,
    #[serde(default)]
    uses: Vec<Usage>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Usage {
    agent: String,
    project: String,
    at: u64,
    session: String,
    source: String,
}
impl Item {
    fn blocked(&self) -> bool {
        self.stamp.protected || self.needs_review || self.shared
    }
    fn record_use(&mut self, p: &Proof, source: &str) -> bool {
        if self.status == Status::Held
            || p.at < self.proof.at
            || !p.context.session_verified
            || p.context.conflict
        {
            return false;
        }
        let (Some(project), Some(session)) = (&p.project, &p.context.session_id) else {
            return false;
        };
        if self.proof.project.as_ref().is_none_or(|x| {
            if cfg!(windows) {
                !x.eq_ignore_ascii_case(project)
            } else {
                x != project
            }
        }) {
            self.shared = true;
        }
        self.uses
            .retain(|v| v.project != *project || v.session != *session);
        if self.uses.len() >= 16 {
            self.uses.remove(0);
        }
        self.uses.push(Usage {
            agent: p.agent.clone(),
            project: project.clone(),
            at: p.at,
            session: session.clone(),
            source: source.into(),
        });
        true
    }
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
    pending: BTreeMap<Arc<str>, Pending>,
    // Exactly one deadline per pending object. Both indices share the path.
    // No scan of thousands of fresh entries on a 250 ms capture tick.
    deadlines: BTreeSet<(Instant, Arc<str>)>,
    resolver: Projects,
    revision: u64,
    count: u64,
    warning: Option<String>,
    last_slice: Instant,
    retry_write: Option<Instant>,
    skipped: u64,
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
        Origin::KernelFile | Origin::KernelKey | Origin::KernelValue | Origin::KernelExecution => {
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
        Origin::KernelValue | Origin::KernelExecution => false,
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
        "protected":item.blocked(),"state":item.status,"registry":registry,
        "shared":item.shared,"uses":item.uses,"movedFrom":item.moved_from,"needsReview":item.needs_review,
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
            deadlines: BTreeSet::new(),
            resolver: Default::default(),
            revision: 0,
            count,
            warning: None,
            last_slice: Instant::now(),
            retry_write: None,
            skipped: 0,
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
        json!({"live":info,"count":self.count,"revision":self.revision,"pending":self.pending.len(),"skipped":self.skipped,"warning":self.warning})
    }
    pub fn toggle(&mut self, enabled: bool) -> DyResult<()> {
        #[cfg(windows)]
        {
            if enabled {
                if self.capture.connected() {
                    return Err("alreadyRecording".into());
                }
                self.warning = None;
                self.skipped = 0;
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
    pub fn finish_capture(&mut self, db: &Store) -> DyResult<()> {
        #[cfg(not(windows))]
        let complete = true;
        #[cfg(windows)]
        let complete = {
            let mut complete = true;
            self.capture.request_stop();
            let start = Instant::now();
            while self.capture.connected() {
                let events = self.capture.drain();
                if events.is_empty() && self.capture.connected() {
                    std::thread::sleep(Duration::from_millis(12));
                }
                for event in events {
                    self.ingest(db, event)
                }
                if start.elapsed() > Duration::from_secs(32) {
                    self.capture.stop();
                    complete = false;
                    break;
                }
            }
            if self.capture.info.status == "error" {
                complete = false;
            }
            self.tools = Default::default();
            self.resolver = Projects::default();
            self.capture.stop();
            complete
        };
        self.flush_pending(db)?;
        if !complete {
            self.warning = Some("captureIncomplete".into());
            return Err("captureIncomplete".into());
        }
        Ok(())
    }
    pub fn flush_pending(&mut self, db: &Store) -> DyResult<()> {
        while !self.pending.is_empty() {
            let batch = self.take_ready(Instant::now() + Duration::from_secs(2));
            if batch.is_empty() {
                return Err("pendingStorage".into());
            }
            self.commit_pending(db, batch)?;
        }
        Ok(())
    }
    fn commit_pending(&mut self, db: &Store, batch: Vec<(Proof, Basis)>) -> DyResult<()> {
        if self.batch(db, batch.iter().cloned()).is_err() {
            let now = Instant::now();
            for (p, basis) in batch {
                let k = Self::lookup(&p);
                self.deadlines.insert((now, k.clone()));
                self.pending.insert(
                    k,
                    Pending {
                        proof: p,
                        basis,
                        received: now,
                    },
                );
            }
            self.retry_write = Some(now);
            self.warning = Some("pendingStorage".into());
            return Err("pendingStorage".into());
        }
        if self.retry_write.take().is_some() && self.warning.as_deref() == Some("pendingStorage") {
            self.warning = None;
        }
        Ok(())
    }
    pub(super) fn import_batch(&mut self, db: &Store, items: Vec<Proof>) -> DyResult<usize> {
        self.batch(db, items.into_iter().map(|p| (p, Basis::Session)))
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
    fn store_one(&mut self, db: &Store, mut p: Proof, basis: Basis) -> DyResult<bool> {
        if !supported(&p) || matches!(p.origin, Origin::KernelValue | Origin::KernelExecution) {
            return Ok(false);
        }
        let mut moved_from = None;
        if p.origin == Origin::KernelFile
            && let Some(previous) = p.verified_file.as_ref()
            && !guard::inspect(Path::new(&p.path)).is_ok_and(|v| v.identity == previous.identity)
        {
            let Some(new_path) = guard::relocated(Path::new(&p.path), previous) else {
                return Ok(false);
            };
            moved_from = Some(std::mem::replace(
                &mut p.path,
                new_path.display().to_string(),
            ));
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
            needs_review: moved_from.is_some(),
            moved_from,
            shared: false,
            uses: vec![],
        };
        if let Some((old_id, raw)) = found {
            let mut old = decode(&raw)?;
            if old.stamp == item.stamp {
                if (old.proof.project != item.proof.project || old.proof.agent != item.proof.agent)
                    && old.record_use(&item.proof, "receipt")
                {
                    db.conn
                        .execute(
                            "UPDATE receipts SET record=?1 WHERE id=?2",
                            params![encode(&old)?, old_id],
                        )
                        .map_err(fail)?;
                    self.revision += 1;
                }
                return Ok(false);
            }
            if old.status == Status::Held
                || (old.stamp.identity != item.stamp.identity
                    && old.proof.origin != Origin::KernelKey)
            {
                // A new file created at the former location must not replace
                // the original's undo record. Retain both under separate IDs.
                db.conn
                    .execute(
                        "UPDATE receipts SET path_key=?1 WHERE id=?2",
                        params![format!("held/{old_id}"), old_id],
                    )
                    .map_err(fail)?;
                self.count += 1;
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

    fn lookup(p: &Proof) -> Arc<str> {
        match (p.origin, p.registry_event) {
            (Origin::KernelKey | Origin::KernelValue, Some(seq)) => {
                format!("key/{:?}/{seq}", p.lineage)
            }
            _ => format!("{:?}/{}", p.lineage, p.path.to_lowercase()),
        }
        .into()
    }
    fn ingest(&mut self, db: &Store, mut p: Proof) {
        if p.origin == Origin::KernelExecution {
            if let Err(e) = self.track_execution(db, &mut p) {
                self.warning = Some(e);
            }
            return;
        }
        self.receive(p);
    }

    fn receive(&mut self, mut p: Proof) {
        if !supported(&p) {
            return;
        }
        if p.origin == Origin::KernelExecution {
            return;
        }
        #[cfg(windows)]
        if matches!(p.origin, Origin::KernelKey | Origin::KernelValue) {
            p.path = keys::short_hive(&p.path);
        }
        let lookup = Self::lookup(&p);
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
                self.deadlines.remove(&(entry.received, lookup.clone()));
                entry.received = Instant::now();
                self.deadlines.insert((entry.received, lookup));
            }
            return;
        }
        if self.pending.contains_key(&lookup) {
            return;
        }
        if self.pending.len() >= 32_768 {
            self.warning = Some("captureBacklog".into());
            self.skipped = self.skipped.saturating_add(1);
            return;
        }
        let basis = self.resolver.bind(&mut p);
        if p.origin == Origin::KernelFile {
            p.verified_file = guard::inspect(Path::new(&p.path))
                .ok()
                .filter(|v| matches_birth(&p, v));
        }
        let received = Instant::now();
        self.deadlines.insert((received, lookup.clone()));
        self.pending.insert(
            lookup,
            Pending {
                proof: p,
                received,
                basis,
            },
        );
    }
    fn take_ready(&mut self, now: Instant) -> Vec<(Proof, Basis)> {
        const SETTLE: Duration = Duration::from_millis(1800);
        let mut batch = Vec::new();
        while batch.len() < 120
            && self
                .deadlines
                .first()
                .is_some_and(|(created, _)| now.saturating_duration_since(*created) >= SETTLE)
        {
            let Some((_, key)) = self.deadlines.pop_first() else {
                break;
            };
            if let Some(entry) = self.pending.remove(&key) {
                batch.push((entry.proof, entry.basis));
            }
        }
        batch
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
            self.ingest(db, event)
        }
        if self.pending.is_empty()
            || self.last_slice.elapsed() < Duration::from_millis(180)
            || self
                .retry_write
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.last_slice = Instant::now();
        let batch = self.take_ready(Instant::now());
        if !batch.is_empty() {
            let _ = self.commit_pending(db, batch);
        }
    }

    pub fn rows(&mut self, db: &mut Store) -> DyResult<Value> {
        self.page(db, i64::MAX)
    }

    /// Report only the historical receipt and last known holding locations.
    /// Never return unverified replacements as actionable files.
    pub fn recovery(&self, db: &Store, before: i64) -> DyResult<Value> {
        if before <= 0 {
            return Err("invalidSelection".into());
        }
        let mut stmt=db.conn.prepare("SELECT r.id,r.record,m.target FROM receipts r LEFT JOIN moving m ON m.id=r.id WHERE r.id<?1 AND (m.id IS NOT NULL OR json_extract(r.record,'$.status')='held') ORDER BY r.id DESC LIMIT 129").map_err(fail)?;
        let mut issues = vec![];
        let mut last = before;
        let mut next = None;
        let rows = stmt
            .query_map([before], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(fail)?;
        for (n, row) in rows.enumerate() {
            if n == 128 {
                next = Some(last);
                break;
            }
            let (id, text, journal) = row.map_err(fail)?;
            last = id;
            let item = decode(&text)?;
            if !supported(&item.proof) {
                continue;
            }
            let p = &item.proof;
            let reason = if journal.is_some() && item.status != Status::Held && !stable(&item) {
                "pendingMove"
            } else if item.status != Status::Held {
                continue;
            } else {
                match stamp(p, &item.location) {
                    Ok(current) if current != item.stamp => "changed",
                    Err(e) if e == "missingArtifact" => "missing",
                    Err(_) => "locked",
                    Ok(_) => match stamp(p, &p.path) {
                        Ok(_) => "occupied",
                        Err(e) if e == "missingArtifact" => continue,
                        Err(_) => "destinationUnknown",
                    },
                }
            };
            let held = if item.status == Status::Held {
                item.location.as_str()
            } else {
                journal.as_deref().unwrap_or(&item.location)
            };
            issues.push(json!({"id":id,"agent":p.agent,"project":p.project,"session":p.context.session_id,
                "original":p.path,"held":held,"reason":reason,"registry":p.origin==Origin::KernelKey,"at":p.at}));
        }
        Ok(json!({"issues":issues,"nextBefore":next}))
    }

    // Cap both filesystem revalidation and IPC allocation per request. Seek
    // by immutable row ID so inserts while viewing do not shift older pages.
    pub fn page(&self, db: &Store, before: i64) -> DyResult<Value> {
        self.page_for(db, before, None)
    }
    pub fn page_for(
        &self,
        db: &Store,
        before: i64,
        project: Option<Option<String>>,
    ) -> DyResult<Value> {
        if before <= 0 {
            return Err("invalidSelection".into());
        }
        const PAGE: usize = 256;
        let mut stmt = db
            .conn
            .prepare("SELECT id,record FROM receipts WHERE id<?1 AND (?3 OR json_extract(record,'$.proof.project') IS ?4) ORDER BY id DESC LIMIT ?2")
            .map_err(fail)?;
        let mut verified = vec![];
        let entries = stmt
            .query_map(
                params![
                    before,
                    (PAGE + 1) as i64,
                    project.is_none(),
                    project.flatten()
                ],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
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
                Decision::Hold => item.status == Status::New && !item.blocked(),
                Decision::AcknowledgeMove => item.needs_review && item.status != Status::Held,
                Decision::Restore | Decision::Purge => {
                    item.status == Status::Held && !item.blocked()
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
            Decision::AcknowledgeMove => item.needs_review = false,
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
        if action == Decision::Restore {
            let original_key = key_of(&item.proof);
            tx.execute(
                "UPDATE receipts SET path_key='replaced/'||id WHERE path_key=?1 AND id<>?2",
                params![original_key, id],
            )
            .map_err(fail)?;
            tx.execute(
                "UPDATE receipts SET path_key=?1 WHERE id=?2",
                params![original_key, id],
            )
            .map_err(fail)?;
        }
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
    #[cfg(windows)]
    fn graceful_stop_drains_more_than_one_wire_batch() {
        use super::super::{Wire, win::Capture};
        let db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        let mut messages = Vec::new();
        for i in 0..5000 {
            let mut p = proof(Path::new(&format!(r"REL\Software\Batch-{i}")), 1000 + i);
            p.origin = Origin::KernelKey;
            p.registry_event = Some(i);
            messages.push(Wire::Proof { item: Box::new(p) });
        }
        messages.push(Wire::Stopped {
            dropped: 0,
            registry_stats: [5000; 4],
        });
        a.capture = Capture::queued(messages);
        a.finish_capture(&db).unwrap();
        assert_eq!(a.count, 5000);
        assert_eq!(a.capture.info.status, "off");
        assert_eq!(a.capture.info.registry_stats, [5000; 4]);
        assert!(a.pending.is_empty() && a.deadlines.is_empty());
    }
    #[cfg(windows)]
    #[test]
    fn missing_end_marker_is_not_reported_as_success() {
        let db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        a.capture = super::super::win::Capture::queued(vec![]);
        assert_eq!(a.finish_capture(&db), Err("captureIncomplete".into()));
    }
    #[test]
    fn storage_failure_preserves_pending_until_retry() {
        let db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        for i in 0..265 {
            let mut p = proof(Path::new(&format!(r"REL\Software\Trial-{i}")), 1000 + i);
            p.origin = Origin::KernelKey;
            p.registry_event = Some(i);
            a.receive(p);
        }
        db.conn.execute_batch("PRAGMA query_only=ON").unwrap();
        assert_eq!(a.flush_pending(&db), Err("pendingStorage".into()));
        assert_eq!(a.pending.len(), 265);
        assert_eq!(a.deadlines.len(), 265);
        assert_eq!(a.count, 0);
        db.conn.execute_batch("PRAGMA query_only=OFF").unwrap();
        a.flush_pending(&db).unwrap();
        a.flush_pending(&db).unwrap();
        assert_eq!(a.count, 265);
        assert!(a.warning.is_none() && a.pending.is_empty());
    }
    #[test]
    fn statement_counts_only_revalidated_files_and_protects_shared_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let global = tmp.path().join("tool.exe");
        std::fs::write(&global, b"verified tool").unwrap();
        let mut db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        let mut p = proof(&global, guard::inspect(&global).unwrap().created);
        let alpha = tmp.path().join("A").display().to_string();
        let beta = tmp.path().join("B").display().to_string();
        p.project = Some(alpha.clone());
        p.context = super::super::sessions::Attribution::verified(
            "session-aaaa-0001",
            &alpha,
            vec![alpha.clone()],
        );
        assert!(a.store_one(&db, p.clone(), Basis::Session).unwrap());
        p.project = Some(beta.clone());
        p.context = super::super::sessions::Attribution::verified(
            "session-bbbb-0002",
            &beta,
            vec![beta.clone()],
        );
        assert!(!a.store_one(&db, p.clone(), Basis::Session).unwrap());
        let summary = a.accounts(&db, i64::MAX).unwrap();
        let rows = summary["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["project"], alpha);
        assert_eq!(rows[0]["outside"], true);
        assert_eq!(rows[0]["shared"], true);
        assert_eq!(rows[0]["blocked"], true);
        assert_eq!(
            a.rows(&mut db).unwrap()["items"][0]["uses"][0]["project"],
            beta
        );
        assert!(a.decide(&mut db, vec![1], Decision::Hold).is_err());
        assert!(
            a.page_for(&db, i64::MAX, Some(Some(beta))).unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            a.page_for(&db, i64::MAX, Some(Some(alpha))).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        std::fs::write(global, b"edited by user").unwrap();
        assert!(
            a.accounts(&db, i64::MAX).unwrap()["rows"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn execution_alone_cannot_create_a_bill_or_cleanup_right() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("private-app.exe");
        std::fs::write(&path, "user").unwrap();
        let db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        let mut p = proof(&path, guard::inspect(&path).unwrap().created);
        p.origin = Origin::KernelExecution;
        a.ingest(&db, p.clone());
        a.flush_pending(&db).unwrap();
        assert!(!a.store_one(&db, p, Basis::Unknown).unwrap());
        assert_eq!(a.count, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "user");
    }
    #[cfg(windows)]
    #[test]
    fn relocation_invalidates_stale_actions_and_requires_review() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("original.txt");
        let dst = d.path().join("new.txt");
        std::fs::write(&src, "verified").unwrap();
        let mut db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        a.store_one(
            &db,
            proof(&src, guard::inspect(&src).unwrap().created),
            Basis::Unknown,
        )
        .unwrap();
        std::fs::rename(&src, &dst).unwrap();
        std::fs::write(&src, "unrelated replacement").unwrap();
        assert_eq!(a.find_moves(&db, i64::MAX).unwrap()["moved"], 1);
        let page = a.rows(&mut db).unwrap();
        let r = &page["items"][0];
        let id = r["id"].as_i64().unwrap();
        assert_ne!(id, 1);
        assert_eq!(r["movedFrom"], src.to_str().unwrap());
        assert_eq!(r["path"], dst.to_str().unwrap());
        assert_eq!(r["protected"], true);
        assert!(a.decide(&mut db, vec![1], Decision::Hold).is_err());
        assert!(a.decide(&mut db, vec![id], Decision::Hold).is_err());
        a.decide(&mut db, vec![id], Decision::AcknowledgeMove)
            .unwrap();
        a.decide(&mut db, vec![id], Decision::Hold).unwrap();
        assert!(!dst.exists());
        assert_eq!(
            std::fs::read_to_string(&src).unwrap(),
            "unrelated replacement"
        );
        a.decide(&mut db, vec![id], Decision::Restore).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "verified");
    }
    #[test]
    fn changed_held_items_keep_read_only_recovery_details() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("held.txt");
        std::fs::write(&path, "original").unwrap();
        let mut db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        a.store_one(
            &db,
            proof(&path, guard::inspect(&path).unwrap().created),
            Basis::Unknown,
        )
        .unwrap();
        a.decide(&mut db, vec![1], Decision::Hold).unwrap();
        let held = PathBuf::from(
            a.rows(&mut db).unwrap()["items"][0]["location"]
                .as_str()
                .unwrap(),
        );
        assert!(
            a.recovery(&db, i64::MAX).unwrap()["issues"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        std::fs::write(&held, "modified test").unwrap();
        assert!(
            a.rows(&mut db).unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let issues = a.recovery(&db, i64::MAX).unwrap();
        assert_eq!(issues["issues"][0]["reason"], "changed");
        assert_eq!(issues["issues"][0]["held"], held.to_str().unwrap());
        assert!(a.decide(&mut db, vec![1], Decision::Purge).is_err());
        assert_eq!(std::fs::read_to_string(&held).unwrap(), "modified test");
        std::fs::remove_file(&held).unwrap();
        assert_eq!(
            a.recovery(&db, i64::MAX).unwrap()["issues"][0]["reason"],
            "missing"
        );
    }
    #[test]
    fn recreation_keeps_both_identities_and_restore_cannot_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("demo.py");
        let mut db = Store::memory().unwrap();
        let mut a = Audit::new(&db).unwrap();
        for (n, text) in ["first", "second"].iter().enumerate() {
            std::fs::write(&path, text).unwrap();
            a.store_one(
                &db,
                proof(&path, guard::inspect(&path).unwrap().created),
                Basis::Unknown,
            )
            .unwrap();
            if n == 0 {
                a.decide(&mut db, vec![1], Decision::Hold).unwrap();
            }
        }
        assert_eq!(a.count, 2);
        assert_eq!(
            a.rows(&mut db).unwrap()["items"].as_array().unwrap().len(),
            2
        );
        assert_eq!(
            a.recovery(&db, i64::MAX).unwrap()["issues"][0]["reason"],
            "occupied"
        );
        assert!(a.decide(&mut db, vec![1], Decision::Restore).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        a.decide(&mut db, vec![2], Decision::Hold).unwrap();
        a.decide(&mut db, vec![1], Decision::Restore).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        assert_eq!(
            a.rows(&mut db).unwrap()["items"].as_array().unwrap().len(),
            2
        );
    }
    #[test]
    fn burst_is_drained_in_bounded_creation_order_without_duplicates() {
        let db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let start = Instant::now();
        for i in 1..=3000 {
            let mut p = proof(Path::new(&format!(r"REL\Software\Demo-{i}")), 1000 + i);
            p.origin = Origin::KernelKey;
            p.registry_event = Some(i);
            audit.receive(p.clone());
            audit.receive(p);
        }
        assert_eq!(audit.pending.len(), 3000);
        assert_eq!(audit.deadlines.len(), audit.pending.len());
        assert!(audit.take_ready(start).is_empty());
        let due = Instant::now() + Duration::from_secs(2);
        let mut seen = HashSet::new();
        for _ in 0..25 {
            let batch = audit.take_ready(due);
            assert_eq!(batch.len(), 120);
            for (p, _) in batch {
                assert!(seen.insert(p.registry_event.unwrap()));
            }
        }
        assert_eq!(seen.len(), 3000);
        assert!(audit.deadlines.is_empty() && audit.pending.is_empty());
    }
    #[test]
    fn subsequent_value_only_reschedules_its_own_deadline() {
        let db = Store::memory().unwrap();
        let mut audit = Audit::new(&db).unwrap();
        let mut p = proof(Path::new(r"REL\Software\Check"), 1000);
        p.origin = Origin::KernelKey;
        p.registry_event = Some(101);
        audit.receive(p.clone());
        let first = audit.deadlines.first().unwrap().0;
        std::thread::sleep(Duration::from_millis(4));
        p.origin = Origin::KernelValue;
        for _ in 0..100 {
            audit.receive(p.clone())
        }
        assert_eq!(audit.deadlines.len(), 1);
        assert!(
            audit
                .take_ready(first + Duration::from_millis(1800))
                .is_empty()
        );
        assert_eq!(
            audit
                .take_ready(Instant::now() + Duration::from_secs(2))
                .len(),
            1
        );
        p.registry_event = Some(102);
        p.origin = Origin::KernelKey;
        audit.receive(p);
        audit.flush_pending(&db).unwrap();
        assert!(audit.pending.is_empty() && audit.deadlines.is_empty());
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
