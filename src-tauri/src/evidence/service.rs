//! Isolate slow filesystem checks, registry access and transcript parsing from
//! CPU-limit updates and emergency stop. Idle means no polling on this thread.
use super::Audit;
use crate::{
    model::{DyResult, Request},
    storage::Store,
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc, RwLock,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Duration,
};

enum Op {
    Change(Request),
    Import(PathBuf),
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
        Ok(Self { tx, cached })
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
        self.call(Op::Import(p))
    }
    pub fn reveal(&self, id: i64) -> DyResult<PathBuf> {
        self.call(Op::Folder(id))?
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| "unsafePath".to_string())
    }
    pub fn finish(&self) {
        let (reply, rx) = mpsc::sync_channel(1);
        if self
            .tx
            .try_send(Envelope {
                op: Op::Exit,
                reply: Some(reply),
            })
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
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
                Op::Import(p) => audit.import(&mut db, &p),
                Op::Folder(id) => audit
                    .reveal(&db, id)
                    .map(|v| Value::String(v.to_string_lossy().into_owned())),
                Op::Change(Request::Capture { enabled }) => {
                    if !enabled {
                        audit.tick(&mut db);
                    }
                    audit.toggle(enabled).map(|()| Value::Null)
                }
                Op::Change(Request::Artifacts) => audit.rows(&mut db),
                Op::Change(Request::EarlierArtifacts { before }) => audit.page(&db, before),
                Op::Change(Request::Decide { ids, action }) => audit.decide(&mut db, ids, action),
                Op::Change(_) => Err("unsupported".into()),
                Op::Exit => {
                    done = true;
                    audit.tick(&mut db);
                    let _ = audit.toggle(false);
                    audit.flush_pending(&db);
                    Ok(Value::Null)
                }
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
