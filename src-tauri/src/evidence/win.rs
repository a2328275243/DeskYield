//! The privileged mode has exactly one job. It subscribes to creation events,
//! checks the process lineage and writes approved metadata to a verified local
//! client. It accepts no command, arbitrary path, plugin or write request.
use super::{LiveInfo, Proof, Wire, trace};
use crate::model::{DyResult, now_ms};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::*,
        System::{Pipes::*, RemoteDesktop::ProcessIdToSessionId, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    },
    core::w,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn raw(h: &impl AsRawHandle) -> HANDLE {
    h.as_raw_handle().cast()
}
fn pipe_name(key: &str) -> String {
    format!(r"\\.\pipe\DeskYield-Audit-{key}")
}
fn stop_event_name(key: &str) -> Vec<u16> {
    wide(&format!(r"Local\DeskYield-Stop-{key}"))
}
fn own(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(h.cast()) })
}

pub(crate) fn process(pid: u32) -> Option<(PathBuf, u64)> {
    query_process(pid, |_| ()).map(|(path, born, _)| (path, born))
}

/// The monitor can read quota counters on the existing identity handle.
/// The event collector requests identity only.
pub(crate) fn query_process<T>(
    pid: u32,
    read: impl FnOnce(HANDLE) -> T,
) -> Option<(PathBuf, u64, T)> {
    // SAFETY: limited query and file time buffers only. No process memory is read.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let h = OwnedHandle::from_raw_handle(h.cast());
        let mut path = [0u16; 4096];
        let mut n = path.len() as u32;
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if QueryFullProcessImageNameW(raw(&h), 0, path.as_mut_ptr(), &mut n) == 0
            || GetProcessTimes(raw(&h), &mut created, &mut exit, &mut kernel, &mut user) == 0
        {
            return None;
        }
        let born = (u64::from(created.dwHighDateTime) << 32) + u64::from(created.dwLowDateTime);
        Some((
            PathBuf::from(String::from_utf16(&path[..n as usize]).ok()?),
            born,
            read(raw(&h)),
        ))
    }
}

pub(crate) fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    // SAFETY: valid output pointer and a local PID.
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0).then_some(id)
}

fn write_wire(pipe: &mut File, event: &Wire) -> io::Result<()> {
    let mut payload = serde_json::to_vec(event)?;
    payload.push(b'\n');
    pipe.write_all(&payload)
}

pub(super) fn collect(key: &str) -> io::Result<()> {
    if key.is_empty() || key.len() > 80 || !key.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let client = key
        .split('-')
        .next()
        .and_then(|n| n.parse::<u32>().ok())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut pipe = OpenOptions::new()
        .write(true)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
        .open(pipe_name(key))?;
    let mut server = 0u32;
    // SAFETY: the pipe is an open local client, SQOS explicitly forbids impersonation.
    if unsafe { GetNamedPipeServerProcessId(raw(&pipe), &mut server) } == 0
        || server != client
        || session(server).is_none()
        || session(server) != session(std::process::id())
        || !crate::platform::same_account(server)
        || process(server).is_none_or(|(p, _)| p != std::env::current_exe().unwrap_or_default())
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // One bit of stop notification. No control message, path or executable
    // can be sent through the one-way metadata connection.
    let stop = own(unsafe { OpenEventW(0x0010_0000, 0, stop_event_name(key).as_ptr()) })?;
    let (send, recv) = mpsc::sync_channel::<Box<Proof>>(8192);
    let mut trace = match trace::Trace::start(send, client) {
        Ok(trace) => trace,
        Err(err) => {
            let _ = write_wire(
                &mut pipe,
                &Wire::Error {
                    message: err.to_string(),
                },
            );
            let _ = pipe.flush();
            thread::sleep(Duration::from_millis(250));
            return Err(err);
        }
    };
    write_wire(
        &mut pipe,
        &Wire::Ready {
            files: trace.files,
            registry: trace.registry,
        },
    )?;
    let mut heartbeat = Instant::now();
    let mut meter = crate::overhead::Meter::default();
    let mut stopping = false;
    loop {
        if !stopping && unsafe { WaitForSingleObject(raw(&stop), 0) } == 0 {
            stopping = true;
            trace.stop_producing();
        }
        match recv.recv_timeout(Duration::from_millis(300)) {
            Ok(item) => write_wire(&mut pipe, &Wire::Proof { item })?,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        if heartbeat.elapsed() >= Duration::from_millis(700) {
            #[cfg(debug_assertions)]
            for message in trace.diagnostics() {
                write_wire(&mut pipe, &Wire::Diagnostic { message })?;
            }
            let usage = Some(meter.measure(&[]));
            write_wire(
                &mut pipe,
                &Wire::Heartbeat {
                    dropped: trace.dropped(),
                    registry_stats: trace.registry_stats(),
                    usage,
                },
            )?;
            heartbeat = Instant::now();
        }
    }
    if !stopping {
        return Err(io::Error::other("Trace consumer ended unexpectedly"));
    }
    write_wire(
        &mut pipe,
        &Wire::Stopped {
            dropped: trace.dropped(),
            registry_stats: trace.registry_stats(),
        },
    )?;
    pipe.flush()
}

struct Connection {
    recv: Receiver<Wire>,
    stop: Arc<AtomicBool>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub struct Capture {
    connection: Option<Connection>,
    pub info: LiveInfo,
}

impl Capture {
    pub fn start(&mut self, elevate: bool) -> DyResult<()> {
        if self.connection.is_some() {
            return Err("alreadyRecording".into());
        }
        let (tx, rx) = mpsc::sync_channel(8192);
        let flag = Arc::new(AtomicBool::new(false));
        let stop = flag.clone();
        thread::Builder::new()
            .name("dy-event-reader".into())
            .spawn(move || {
                if let Err(e) = connect(&tx, &stop, elevate)
                    && !stop.load(Ordering::Acquire)
                {
                    let _ = tx.try_send(Wire::Error {
                        message: e.to_string(),
                    });
                }
            })
            .map_err(|e| format!("capture|{e}"))?;
        self.info = LiveInfo {
            status: "starting".into(),
            ..Default::default()
        };
        self.connection = Some(Connection {
            recv: rx,
            stop: flag,
        });
        Ok(())
    }
    pub fn stop(&mut self) {
        self.connection = None;
        self.info.status = "off".into();
        self.info.files = false;
        self.info.registry = false;
        self.info.usage = None;
        self.info.error = None;
    }
    pub(super) fn request_stop(&mut self) {
        if let Some(c) = self.connection.as_ref() {
            c.stop.store(true, Ordering::Release);
            self.info.status = "stopping".into();
        }
    }
    pub(super) fn connected(&self) -> bool {
        self.connection.is_some()
    }
    #[cfg(test)]
    pub(super) fn queued(messages: Vec<Wire>) -> Self {
        let (tx, rx) = mpsc::sync_channel(messages.len());
        for item in messages {
            tx.send(item).unwrap();
        }
        Self {
            connection: Some(Connection {
                recv: rx,
                stop: Arc::new(AtomicBool::new(false)),
            }),
            info: LiveInfo {
                status: "on".into(),
                ..Default::default()
            },
        }
    }
    pub fn drain(&mut self) -> Vec<Proof> {
        let mut result = Vec::new();
        let Some(c) = &self.connection else {
            return result;
        };
        let mut ended = false;
        for _ in 0..4096 {
            match c.recv.try_recv() {
                Ok(Wire::Ready { files, registry }) => {
                    self.info.files = files;
                    self.info.registry = registry;
                    if !c.stop.load(Ordering::Acquire) {
                        self.info.status = "on".into();
                    }
                }
                Ok(Wire::Heartbeat {
                    dropped,
                    registry_stats,
                    usage,
                }) => {
                    self.info.dropped = dropped;
                    self.info.registry_stats = registry_stats;
                    self.info.usage = usage;
                }
                Ok(Wire::Proof { item }) => result.push(*item),
                Ok(Wire::Stopped {
                    dropped,
                    registry_stats,
                }) => {
                    self.info.dropped = dropped;
                    self.info.registry_stats = registry_stats;
                    self.info.status = "off".into();
                    self.info.files = false;
                    self.info.registry = false;
                    self.info.usage = None;
                    self.connection = None;
                    return result;
                }
                #[cfg(debug_assertions)]
                Ok(Wire::Diagnostic { message }) => {
                    eprintln!("DeskYield test-key diagnostic {message}")
                }
                Ok(Wire::Error { message }) => {
                    self.info.error = Some(message);
                    ended = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ended = true;
                    break;
                }
            }
        }
        if ended {
            self.connection = None;
            self.info.status = "error".into();
            self.info.files = false;
            self.info.registry = false;
            self.info.usage = None;
            self.info
                .error
                .get_or_insert_with(|| "captureIncomplete".into());
        }
        result
    }
}

fn elevated_worker(key: &str) -> io::Result<OwnedHandle> {
    let program = std::env::current_exe()?;
    let path = wide(program.to_str().ok_or(io::ErrorKind::InvalidInput)?);
    let params = wide(&format!("--dy-capture {key}"));
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: path.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: fixed verb, same executable and one numeric pipe suffix. No shell command is accepted.
    unsafe {
        if ShellExecuteExW(&mut request) == 0 || request.hProcess.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(request.hProcess.cast()))
    }
}

fn connect(out: &SyncSender<Wire>, stop: &AtomicBool, elevate: bool) -> io::Result<()> {
    let key = format!("{}-{}", std::process::id(), now_ms());
    let signal = own(unsafe { CreateEventW(null(), 1, 0, stop_event_name(&key).as_ptr()) })?;
    let name = wide(&pipe_name(&key));
    // SAFETY: first-instance, local-only, incoming metadata. Verify the actual peer below.
    let mut pipe = unsafe {
        let p = CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            262144,
            0,
            null(),
        );
        if p == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        File::from_raw_handle(p.cast())
    };
    let worker = if elevate {
        elevated_worker(&key)?
    } else {
        use std::os::windows::process::CommandExt;
        let child = std::process::Command::new(std::env::current_exe()?)
            .arg("--dy-capture")
            .arg(&key)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        OwnedHandle::from(child)
    };
    let start = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        // SAFETY: non-blocking pipe created above. No overlapped structure required.
        if unsafe { ConnectNamedPipe(raw(&pipe), null_mut()) } != 0 {
            break;
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error().unwrap_or(-1) as u32 {
            ERROR_PIPE_CONNECTED => break,
            ERROR_PIPE_LISTENING if start.elapsed() < Duration::from_secs(20) => {
                thread::sleep(Duration::from_millis(40))
            }
            _ => return Err(err),
        }
    }
    let mut pid = 0u32;
    // SAFETY: the process handle remains open throughout the connection, avoiding PID recycling.
    if unsafe { GetNamedPipeClientProcessId(raw(&pipe), &mut pid) } == 0
        || pid == 0
        || pid != unsafe { GetProcessId(raw(&worker)) }
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut pending = Vec::new();
    let mut buffer = [0u8; 32768];
    let mut stopping = None;
    loop {
        if stop.load(Ordering::Acquire) && stopping.is_none() {
            if unsafe { SetEvent(raw(&signal)) } == 0 {
                return Err(io::Error::last_os_error());
            }
            stopping = Some(Instant::now());
        }
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(30)) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut available = 0u32;
        // SAFETY: no reads from an unverified client. Query byte count only.
        if unsafe {
            PeekNamedPipe(
                raw(&pipe),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let n = pipe.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buffer[..n]);
        let mut consumed = 0;
        while let Some(pos) = pending[consumed..].iter().position(|&c| c == b'\n') {
            let msg: Wire = serde_json::from_slice(&pending[consumed..consumed + pos])?;
            let complete = matches!(msg, Wire::Stopped { .. });
            if out.send(msg).is_err() || complete {
                return Ok(());
            }
            consumed += pos + 1;
        }
        pending.drain(..consumed);
        if pending.len() > 128 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}
