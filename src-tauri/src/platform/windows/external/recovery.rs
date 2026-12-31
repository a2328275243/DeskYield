//! On-demand crash recovery for limits on existing processes. The desktop
//! duplicates *only* a quota/priority handle or a handle to its own CPU job.
//! No PID-based re-opening, persistent service, elevated token or path input.
use super::{api, birth, check, raw, same_account};
use crate::{evidence::win, model::DyResult};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    ptr::null_mut,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    System::{Diagnostics::ToolHelp::*, Threading::*},
};

#[derive(Serialize, Deserialize, Clone, Copy)]
pub(super) enum Undo {
    Cpu,
    Priority,
    Pages {
        prior: u32,
    },
    Resident {
        before: super::pacing::Limits,
        applied: u64,
    },
}

#[derive(Serialize, Deserialize)]
enum Frame {
    Arm {
        seq: u64,
        handle: usize,
        pid: u32,
        created: u64,
        undo: Undo,
    },
    Done {
        seq: u64,
        retry: bool,
    },
    Ping,
    #[cfg(test)]
    SlowReader,
}

struct Peer {
    process: Child,
    input: mpsc::SyncSender<Frame>,
    replies: mpsc::Receiver<u64>,
    failed: Arc<AtomicBool>,
    awaiting_pong: Arc<AtomicBool>,
    ping_at: Instant,
    seq: u64,
}
type Shared = Arc<Mutex<Peer>>;
static PEER: OnceLock<Mutex<Weak<Mutex<Peer>>>> = OnceLock::new();
static LAST_FAILURE: Mutex<Option<Instant>> = Mutex::new(None);

fn backoff() {
    if let Ok(mut when) = LAST_FAILURE.lock() {
        *when = Some(Instant::now());
    }
}

pub(crate) fn pid() -> Option<u32> {
    let peer = PEER.get()?.lock().ok()?.upgrade()?;
    let mut p = peer.lock().ok()?;
    if p.process.try_wait().ok()?.is_some() {
        return None;
    }
    Some(p.process.id())
}
fn unavailable() -> String {
    "recoveryUnavailable".into()
}

impl Peer {
    fn acquire() -> DyResult<Shared> {
        let mut slot = PEER
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| unavailable())?;
        if let Some(peer) = slot.upgrade() {
            if peer.lock().is_ok_and(|mut p| p.healthy()) {
                return Ok(peer);
            }
            return Err(unavailable());
        }
        // A batch should experience at most one startup timeout, even when
        // hundreds of workers are eligible in a single scheduler pass.
        if LAST_FAILURE
            .lock()
            .is_ok_and(|v| v.is_some_and(|t| t.elapsed() < Duration::from_secs(8)))
        {
            return Err(unavailable());
        }
        let peer = Self::launch().inspect_err(|_| backoff())?;
        let peer = Arc::new(Mutex::new(peer));
        *slot = Arc::downgrade(&peer);
        Ok(peer)
    }
    fn launch() -> DyResult<Self> {
        let mut c = Command::new(std::env::current_exe().map_err(api)?);
        #[cfg(not(test))]
        c.arg("--dy-restore");
        #[cfg(test)]
        c.args([
            "--ignored",
            "--exact",
            "platform::windows::external::recovery::tests::rescue_fixture",
            "--nocapture",
        ])
        .env("DY_RECOVERY_FIXTURE", "yes");
        let mut process = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(api)?;
        let mut pipe = process.stdin.take().ok_or_else(unavailable)?;
        let output = process.stdout.take().ok_or_else(unavailable)?;
        let (tx, replies) = mpsc::sync_channel(8);
        let failed = Arc::new(AtomicBool::new(false));
        let broken = failed.clone();
        let awaiting_pong = Arc::new(AtomicBool::new(false));
        let pending = awaiting_pong.clone();
        // A child that stops reading a synchronous Windows pipe must never
        // block Release All, dropping a ticket or the next telemetry sample.
        let (input, frames) = mpsc::sync_channel::<Frame>(512);
        std::thread::Builder::new()
            .name("dy-restore-write".into())
            .spawn(move || {
                let mut bytes = Vec::with_capacity(256);
                while let Ok(frame) = frames.recv() {
                    bytes.clear();
                    if serde_json::to_writer(&mut bytes, &frame).is_err() {
                        break;
                    }
                    bytes.push(b'\n');
                    if pipe.write_all(&bytes).is_err() {
                        break;
                    }
                }
                broken.store(true, Ordering::Release);
            })
            .map_err(api)?;
        let ended = failed.clone();
        std::thread::Builder::new()
            .name("dy-restore-ack".into())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    if line.trim() == "DY-PONG" {
                        pending.store(false, Ordering::Release);
                        continue;
                    }
                    if let Some(n) = line
                        .split("DY-READY ")
                        .nth(1)
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        && tx.send(n).is_err()
                    {
                        break;
                    }
                }
                ended.store(true, Ordering::Release);
            })
            .map_err(api)?;
        let peer = Self {
            process,
            input,
            replies,
            failed,
            awaiting_pong,
            ping_at: Instant::now(),
            seq: 0,
        };
        peer.wait(0)?;
        Ok(peer)
    }
    fn wait(&self, n: u64) -> DyResult<()> {
        let timeout = if n == 0 {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(450)
        };
        match self.replies.recv_timeout(timeout) {
            Ok(ack) if ack == n => Ok(()),
            Ok(u64::MAX) => Err("externalStale".into()),
            _ => {
                self.failed.store(true, Ordering::Release);
                Err(unavailable())
            }
        }
    }
    fn send(&self, frame: Frame) -> DyResult<()> {
        if self.input.try_send(frame).is_err() {
            self.failed.store(true, Ordering::Release);
            return Err(unavailable());
        }
        Ok(())
    }
    fn healthy(&mut self) -> bool {
        if self.failed.load(Ordering::Acquire) || !matches!(self.process.try_wait(), Ok(None)) {
            return false;
        }
        if self.awaiting_pong.load(Ordering::Acquire) {
            if self.ping_at.elapsed() >= Duration::from_secs(8) {
                self.failed.store(true, Ordering::Release);
                return false;
            }
        } else if self.ping_at.elapsed() >= Duration::from_secs(4) {
            self.ping_at = Instant::now();
            self.awaiting_pong.store(true, Ordering::Release);
            if self.send(Frame::Ping).is_err() {
                return false;
            }
        }
        true
    }
}

pub(super) struct Ticket {
    peer: Shared,
    seq: u64,
    retry: bool,
}
impl Ticket {
    pub fn arm(handle: &OwnedHandle, undo: Undo) -> DyResult<Self> {
        let peer = Peer::acquire()?;
        let seq = {
            let mut p = peer.lock().map_err(|_| unavailable())?;
            let mut duplicated = null_mut();
            let h = raw(handle);
            let (pid, created, rights) = match undo {
                // JOB_OBJECT_SET_ATTRIBUTES | JOB_OBJECT_QUERY. In particular, no termination right.
                Undo::Cpu => (0, 0, 0x0002 | 0x0004),
                _ => {
                    let pid = unsafe { GetProcessId(h) };
                    if pid <= 4 {
                        return Err(unavailable());
                    }
                    let rights = PROCESS_QUERY_INFORMATION
                        | PROCESS_SYNCHRONIZE
                        | if matches!(undo, Undo::Resident { .. }) {
                            PROCESS_SET_QUOTA
                        } else {
                            PROCESS_SET_INFORMATION
                        };
                    (pid, birth(h)?, rights)
                }
            };
            // SAFETY: the caller has already validated the object. The exact
            // child handle is retained. The child owns the duplicate on success.
            unsafe {
                check(DuplicateHandle(
                    GetCurrentProcess(),
                    h,
                    p.process.as_raw_handle().cast(),
                    &mut duplicated,
                    rights,
                    0,
                    0,
                ))
                .map_err(api)?;
            }
            p.seq += 1;
            let seq = p.seq;
            p.send(Frame::Arm {
                seq,
                handle: duplicated as usize,
                pid,
                created,
                undo,
            })
            .inspect_err(|_| backoff())?;
            if let Err(e) = p.wait(seq) {
                if p.failed.load(Ordering::Acquire) {
                    backoff();
                }
                let _ = p.send(Frame::Done { seq, retry: false });
                return Err(e);
            }
            seq
        };
        Ok(Self {
            peer,
            seq,
            retry: false,
        })
    }
    pub fn healthy(&self) -> bool {
        self.peer.lock().is_ok_and(|mut p| p.healthy())
    }
    pub fn retry_on_drop(&mut self) {
        self.retry = true;
    }
    pub fn disarm(&mut self) {
        self.retry = false;
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Ok(p) = self.peer.lock() {
            let _ = p.send(Frame::Done {
                seq: self.seq,
                retry: self.retry,
            });
        }
        // The final Arc lets the writer flush its remaining frames and close.
    }
}

fn trusted_parent() -> bool {
    let me = std::process::id();
    // SAFETY: only inspect the parent of this worker. An unrelated caller
    // cannot supply a PID or invoke the protocol as a command-line controller.
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return false;
        }
        let handle = OwnedHandle::from_raw_handle(h.cast());
        let mut p = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(raw(&handle), &mut p);
        while more != 0 {
            if p.th32ProcessID == me {
                let parent = p.th32ParentProcessID;
                let (Some((a, earlier)), Some((b, later))) =
                    (win::process(parent), win::process(me))
                else {
                    return false;
                };
                return earlier <= later
                    && a == b
                    && same_account(parent)
                    && win::session(parent).is_some()
                    && win::session(parent) == win::session(me);
            }
            more = Process32NextW(raw(&handle), &mut p);
        }
    }
    false
}

struct Entry {
    handle: OwnedHandle,
    pid: u32,
    created: u64,
    undo: Undo,
}
impl Entry {
    fn valid(&self) -> bool {
        let h = raw(&self.handle);
        match self.undo {
            Undo::Cpu => self.pid == 0 && self.created == 0,
            _ => unsafe {
                self.pid > 4
                    && GetProcessId(h) == self.pid
                    && birth(h) == Ok(self.created)
                    && WaitForSingleObject(h, 0) == WAIT_TIMEOUT
            },
        }
    }
    fn restore(&self) {
        if !self.valid() {
            return;
        }
        match self.undo {
            Undo::Cpu => {
                let _ = super::reset_job(&self.handle);
            }
            _ => super::pacing::recover(&self.handle, self.undo),
        }
    }
}

fn run() {
    if !trusted_parent() {
        return;
    }
    let mut pending: BTreeMap<u64, Entry> = BTreeMap::new();
    let mut output = std::io::stdout().lock();
    let ack = |out: &mut std::io::StdoutLock<'_>, seq| {
        writeln!(out, "DY-READY {seq}")
            .and_then(|_| out.flush())
            .is_ok()
    };
    if !ack(&mut output, 0u64) {
        return;
    }
    let mut last = 0u64;
    let mut input = std::io::stdin().lock();
    use std::io::Read;
    loop {
        let mut line = Vec::new();
        if !matches!(
            input.by_ref().take(1025).read_until(b'\n', &mut line),
            Ok(1..=1024)
        ) {
            break;
        }
        let Ok(frame) = serde_json::from_slice::<Frame>(&line) else {
            break;
        };
        match frame {
            Frame::Ping => {
                if writeln!(output, "DY-PONG")
                    .and_then(|_| output.flush())
                    .is_err()
                {
                    break;
                }
            }
            #[cfg(test)]
            Frame::SlowReader => std::thread::sleep(Duration::from_millis(1500)),
            Frame::Arm {
                seq,
                handle,
                pid,
                created,
                undo,
            } => {
                if seq <= last || handle == 0 || handle == usize::MAX || pending.len() >= 8192 {
                    break;
                }
                last = seq;
                // SAFETY: this number comes only from the verified parent's
                // successful DuplicateHandle call into this very process.
                let entry = Entry {
                    handle: unsafe { OwnedHandle::from_raw_handle(handle as HANDLE) },
                    pid,
                    created,
                    undo,
                };
                if !entry.valid() {
                    if !ack(&mut output, u64::MAX) {
                        break;
                    }
                    continue;
                }
                pending.insert(seq, entry);
                if !ack(&mut output, seq) {
                    break;
                }
            }
            Frame::Done { seq, retry } => {
                if let Some(entry) = pending.remove(&seq)
                    && retry
                {
                    entry.restore()
                }
            }
        }
    }
    // EOF is also delivered after abrupt parent death. Newest first covers
    // a controller interrupted between changing an existing cap and retiring it.
    for entry in pending.into_values().rev() {
        entry.restore()
    }
}

pub(crate) fn maybe_worker() -> bool {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|s| s == "--dy-restore") {
        return false;
    }
    if args.next().is_none() {
        run()
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalled_reader_does_not_block_the_controller_or_unboundedly_buffer() {
        let mut peer = Peer::launch().unwrap();
        peer.send(Frame::SlowReader).unwrap();
        let start = Instant::now();
        let rejected =
            (1..100_000).any(|seq| peer.send(Frame::Done { seq, retry: false }).is_err());
        assert!(rejected);
        assert!(start.elapsed() < Duration::from_millis(750));
        assert!(!peer.healthy());
        drop(peer.input);
        assert!(peer.process.wait().unwrap().success());
    }
    #[test]
    fn heartbeat_checks_replies_without_blocking_the_worker_loop() {
        let mut peer = Peer::launch().unwrap();
        peer.ping_at = Instant::now() - Duration::from_secs(5);
        assert!(peer.healthy());
        let start = Instant::now();
        while peer.awaiting_pong.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!peer.awaiting_pong.load(Ordering::Acquire));
        peer.send(Frame::SlowReader).unwrap();
        peer.ping_at = Instant::now() - Duration::from_secs(5);
        assert!(peer.healthy());
        peer.ping_at = Instant::now() - Duration::from_secs(9);
        assert!(!peer.healthy());
        drop(peer.input);
        assert!(peer.process.wait().unwrap().success());
    }
    #[test]
    #[ignore = "only used via the local recovery protocol"]
    fn rescue_fixture() {
        if std::env::var_os("DY_RECOVERY_FIXTURE").is_some() {
            super::run()
        }
    }
}
