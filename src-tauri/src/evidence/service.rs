//! Isolate slow filesystem checks, registry access and transcript parsing from
//! CPU-limit updates and emergency stop. Idle means no polling on this thread.
use super::{Audit, Proof, receipts};
use crate::{
    model::{DyResult, Request},
    storage::Store,
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Duration,
};

enum Op {
    Change(Request),
    ImportBatch(Vec<Proof>),
    Folder(i64),
    Exit,
}
type Answer = SyncSender<DyResult<Value>>;
struct Envelope {
    op: Op,
    reply: Option<Answer>,
}
#[derive(Clone)]
pub struct Service {
    tx: SyncSender<Envelope>,
    cached: Arc<RwLock<Value>>,
    import_gate: Arc<Mutex<()>>,
}

impl Service {
    pub fn new(db: Store) -> DyResult<Self> {
        let audit = Audit::new(&db)?;
        let (tx, rx) = mpsc::sync_channel(24);
        let cached = Arc::new(RwLock::new(audit.status()));
        let status = cached.clone();
        thread::Builder::new()
            .name("dy-receipts".into())
            .spawn(move || run(rx, db, audit, status))
            .map_err(|e| format!("storage|{e}"))?;
        Ok(Self {
            tx,
            cached,
            import_gate: Default::default(),
        })
    }
    fn call(&self, op: Op) -> DyResult<Value> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Envelope {
                op,
                reply: Some(reply),
            })
            .map_err(|_| "captureBacklog")?;
        rx.recv().map_err(|_| "internal".to_string())?
    }
    pub fn status(&self) -> Value {
        self.cached.read().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn handle(&self, r: Request) -> DyResult<Value> {
        self.call(Op::Change(r))
    }
    pub fn import(&self, p: PathBuf) -> DyResult<Value> {
        // Parsing runs on the calling blocking worker, never the ETW drain or
        // scheduler. Permit only one bounded transcript in memory. Recheck
        // live identities in short batches on the writer thread.
        let _guard = self.import_gate.try_lock().map_err(|_| "importBusy")?;
        let mut proofs = receipts::read(&p)?.into_iter();
        let mut count = 0u64;
        while proofs.len() > 0 {
            let items = proofs.by_ref().take(32).collect();
            match self.call(Op::ImportBatch(items)) {
                Ok(n) => count += n.as_u64().ok_or("internal")?,
                Err(err) if count > 0 => return Ok(serde_json::json!({"count":count,"error":err})),
                Err(err) => return Err(err),
            }
        }
        Ok(serde_json::json!({"count":count}))
    }
    pub fn reveal(&self, id: i64) -> DyResult<PathBuf> {
        self.call(Op::Folder(id))?
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| "unsafePath".to_string())
    }
    pub fn finish(&self) {
        let _ = self.shutdown();
    }
    pub fn shutdown(&self) -> DyResult<()> {
        let _guard = self.import_gate.lock().map_err(|_| "internal")?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .send(Envelope {
                op: Op::Exit,
                reply: Some(reply),
            })
            .map_err(|_| "internal")?;
        rx.recv().map_err(|_| "internal")??;
        Ok(())
    }
}

fn run(rx: Receiver<Envelope>, mut db: Store, mut audit: Audit, status: Arc<RwLock<Value>>) {
    loop {
        let envelope = if audit.capturing() {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(r) => Some(r),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => break,
            }
        } else {
            match rx.recv() {
                Ok(r) => Some(r),
                Err(_) => break,
            }
        };
        let mut result = Ok(Value::Null);
        let mut reply = None;
        let mut done = false;
        if let Some(e) = envelope {
            reply = e.reply;
            result = match e.op {
                Op::ImportBatch(items) => audit.import_batch(&db, items).map(Value::from),
                Op::Folder(id) => audit
                    .reveal(&db, id)
                    .map(|v| Value::String(v.to_string_lossy().into_owned())),
                Op::Change(Request::Capture { enabled: true }) => {
                    audit.toggle(true).map(|()| Value::Null)
                }
                Op::Change(Request::Capture { enabled: false }) | Op::Exit => {
                    if let Ok(mut s) = status.write() {
                        s["live"]["status"] = Value::String("stopping".into());
                    }
                    let stopped = audit.finish_capture(&db);
                    done = matches!(e.op, Op::Exit) && stopped.is_ok();
                    stopped.map(|()| Value::Null)
                }
                Op::Change(Request::Artifacts) => audit.rows(&mut db),
                Op::Change(Request::Accounts { before }) => {
                    audit.accounts(&db, before.unwrap_or(i64::MAX))
                }
                Op::Change(Request::ProjectFiles { project, before }) => {
                    audit.page_for(&db, before.unwrap_or(i64::MAX), Some(project))
                }
                Op::Change(Request::FindMoves { before }) => {
                    audit.find_moves(&db, before.unwrap_or(i64::MAX))
                }
                Op::Change(Request::Recovery { before }) => {
                    audit.recovery(&db, before.unwrap_or(i64::MAX))
                }
                Op::Change(Request::EarlierArtifacts { before }) => audit.page(&db, before),
                Op::Change(Request::Decide { ids, action }) => audit.decide(&mut db, ids, action),
                Op::Change(_) => Err("unsupported".into()),
            };
        }
        audit.tick(&mut db);
        if let Ok(mut s) = status.write() {
            *s = audit.status()
        }
        if let Some(tx) = reply {
            let _ = tx.send(result);
        }
        if done {
            break;
        }
    }
}
