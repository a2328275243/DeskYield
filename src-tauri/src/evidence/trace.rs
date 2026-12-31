//! Real-time, non-persistent Windows tracing. The collector ignores all file opens,
//! reads, rewrites and deletes, and all registry writes other than newly created keys.
//! Worker input is Windows event metadata. Only positively attributed creations exit.
use super::{
    Origin, Proof,
    win::{self, session},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::SyncSender,
    },
    thread,
};
use windows_sys::{
    Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::QueryDosDeviceW,
        System::Diagnostics::{Etw::*, ToolHelp::*},
    },
    core::GUID,
};

const PROCESSES: GUID = GUID::from_u128(0x22fb2cd6_0e7b_422b_a0c7_2fad1fd0e716);
const FILES: GUID = GUID::from_u128(0xedd08927_9cc4_4e65_b970_c2560fb5c289);
const REGISTRY: GUID = GUID::from_u128(0x70eb4f03_c1de_4f73_a051_33d13d5413bd);
const WIN_EPOCH: u64 = 116444736000000000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[repr(C)]
struct Props {
    base: EVENT_TRACE_PROPERTIES,
    names: [u16; 512],
}
impl Props {
    fn new() -> Self {
        let mut p = Self {
            base: EVENT_TRACE_PROPERTIES::default(),
            names: [0; 512],
        };
        p.base.Wnode.BufferSize = size_of::<Self>() as u32;
        p.base.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        p.base.Wnode.ClientContext = 1;
        p.base.BufferSize = 64;
        p.base.MaximumBuffers = 128;
        p.base.FlushTimer = 1;
        p.base.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        p.base.LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        p
    }
}

struct Session(CONTROLTRACE_HANDLE);
impl Drop for Session {
    fn drop(&mut self) {
        let mut props = Props::new();
        // SAFETY: stop only the uniquely named real-time session created by this instance.
        unsafe {
            ControlTraceW(self.0, null(), &mut props.base, EVENT_TRACE_CONTROL_STOP);
        }
    }
}

pub(super) struct Trace {
    #[cfg(debug_assertions)]
    diagnostics: Arc<std::sync::Mutex<Vec<String>>>,
    session: Option<Session>,
    consumer: Option<thread::JoinHandle<()>>,
    dropped: Arc<AtomicU64>,
    registry_stats: Arc<[AtomicU64; 4]>,
    pub files: bool,
    pub registry: bool,
}

impl Drop for Trace {
    fn drop(&mut self) {
        self.session.take();
        if let Some(h) = self.consumer.take() {
            let _ = h.join();
        }
    }
}

impl Trace {
    pub fn stop_producing(&mut self) {
        if let Some(session) = self.session.take() {
            // Let the sender continue draining while Windows flushes ETW.
            // Its channel closes only after the consumer releases Context.
            let _ = thread::Builder::new()
                .name("dy-end-trace".into())
                .spawn(move || drop(session));
        }
    }
    #[cfg(debug_assertions)]
    fn take_diagnostics(&self) -> Vec<String> {
        std::mem::take(&mut *self.diagnostics.lock().unwrap())
    }
    #[cfg(debug_assertions)]
    pub fn diagnostics(&self) -> Vec<String> {
        self.take_diagnostics()
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
    pub fn registry_stats(&self) -> [u64; 4] {
        std::array::from_fn(|i| self.registry_stats[i].load(Ordering::Relaxed))
    }
    pub fn start(out: SyncSender<Box<Proof>>, parent: u32) -> io::Result<Self> {
        let mut props = Props::new();
        let mut controller = CONTROLTRACE_HANDLE::default();
        let mut name = wide(&format!(
            "DeskYield-Creations-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        // SAFETY: the WNODE buffer includes 512 trailing WCHARs for in/out logger names.
        let code = unsafe { StartTraceW(&mut controller, name.as_ptr(), &mut props.base) };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let session = Session(controller);
        let enable = |id: &GUID, mask: u64| {
            // SAFETY: only manifest-defined Windows kernel events, no stack capture or event log files.
            unsafe {
                EnableTraceEx2(
                    controller,
                    id,
                    EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                    TRACE_LEVEL_VERBOSE as u8,
                    mask,
                    0,
                    2000,
                    null(),
                )
            }
        };
        let process_code = enable(&PROCESSES, 0x10);
        if process_code != 0 {
            return Err(io::Error::from_raw_os_error(process_code as i32));
        }
        let file_code = enable(&FILES, 0x1000);
        // A create can be relative to a pre-existing key handle. An ensuing set
        // on that very object can give its complete native name. Never read value data.
        let registry_code = enable(&REGISTRY, 0x1100);
        if file_code != 0 && registry_code != 0 {
            return Err(io::Error::from_raw_os_error(file_code as i32));
        }
        let dropped = Arc::new(AtomicU64::new(0));
        let mut context = Box::new(Context::new(parent, out, dropped.clone()));
        let registry_stats = context.registry_stats.clone();
        #[cfg(debug_assertions)]
        let diagnostics = context.diagnostics.clone();
        let mut log = EVENT_TRACE_LOGFILEW {
            LoggerName: name.as_mut_ptr(),
            Anonymous1: EVENT_TRACE_LOGFILEW_0 {
                ProcessTraceMode: PROCESS_TRACE_MODE_EVENT_RECORD | PROCESS_TRACE_MODE_REAL_TIME,
            },
            Anonymous2: EVENT_TRACE_LOGFILEW_1 {
                EventRecordCallback: Some(callback),
            },
            Context: (&mut *context as *mut Context).cast(),
            ..Default::default()
        };
        // SAFETY: Context and name are owned by the one consumer thread until ProcessTrace exits.
        let handle = unsafe { OpenTraceW(&mut log) };
        if handle.Value == u64::MAX || handle.Value == usize::MAX as u64 {
            return Err(io::Error::last_os_error());
        }
        let consumer = thread::Builder::new()
            .name("dy-creation-events".into())
            .spawn(move || {
                let _keep = (context, name);
                // SAFETY: this thread is the sole consumer; stopping our session unblocks ProcessTrace.
                unsafe {
                    ProcessTrace(&handle, 1, null(), null());
                    CloseTrace(handle);
                }
            })?;
        Ok(Self {
            session: Some(session),
            consumer: Some(consumer),
            dropped,
            registry_stats,
            files: file_code == 0,
            registry: registry_code == 0,
            #[cfg(debug_assertions)]
            diagnostics,
        })
    }
}

#[derive(Debug, Clone)]
struct Actor {
    born: u64,
    root: u32,
    agent: &'static str,
    chain: String,
    lineage: Vec<(u32, u64)>,
}

pub(crate) fn is_agent(path: &Path) -> Option<&'static str> {
    let p = path.to_str()?.replace('/', "\\").to_lowercase();
    let name = p.rsplit('\\').next()?;
    if !path.is_absolute() || p.split('\\').any(|s| matches!(s, "." | "..")) {
        return None;
    }
    let win_package = |name: &str| {
        p.rsplit_once("\\node_modules\\")
            .and_then(|(_, relative)| relative.strip_prefix(name))
            .is_some_and(|suffix| {
                suffix.starts_with('\\')
                    || suffix.starts_with("-win32-x64\\")
                    || suffix.starts_with("-win32-arm64\\")
            })
    };
    // Keep this stricter than display recognition. No plugins, general IDEs,
    // browsers, shell names, session labels or temporal associations qualify.
    match name {
        "codex.exe"
            if (p.contains("\\windowsapps\\openai.codex_")
                && p.ends_with("\\app\\resources\\codex.exe"))
                || win_package("@openai\\codex")
                || p.ends_with("\\.codex\\bin\\codex.exe") =>
        {
            Some("Codex")
        }
        "claude.exe"
            if p.ends_with("\\.local\\bin\\claude.exe")
                || p.contains("\\.local\\share\\claude\\")
                || win_package("@anthropic-ai\\claude-code")
                || p.contains("\\anthropic.claude-code-")
                || p.contains("\\claude-code\\") =>
        {
            Some("Claude Code")
        }
        "opencode.exe"
            if p.contains("\\.opencode\\bin\\")
                || p.contains("\\node_modules\\opencode-windows-x64\\")
                || p.contains("\\node_modules\\opencode-windows-arm64\\")
                || win_package("opencode-ai")
                || p.contains("\\opencode\\bin\\") =>
        {
            Some("OpenCode")
        }
        "dsh.exe"
            if p.contains("\\@deepseek-ai\\dsh\\")
                || p.contains("\\deepseek harness\\resources\\runtime\\")
                || p.contains("\\.dsh\\bin\\") =>
        {
            Some("DeepSeek Harness")
        }
        "qwen.exe" | "qwen-code.exe"
            if p.contains("\\@qwen-code\\qwen-code\\") || p.contains("\\.qwen\\bin\\") =>
        {
            Some("Qwen Code")
        }
        "kimi.exe" | "kimi-cli.exe"
            if p.contains("\\uv\\tools\\kimi-cli\\")
                || p.contains("\\.local\\bin\\")
                || p.contains("\\.kimi\\") =>
        {
            Some("Kimi Code")
        }
        "codebuddy.exe" | "codebuddy-code.exe"
            if p.contains("\\@tencent-ai\\codebuddy-code\\")
                || p.contains("\\.codebuddy\\bin\\") =>
        {
            Some("CodeBuddy")
        }
        "qodercli.exe" | "qodercli-cn.exe"
            if p.contains("\\@qoder-ai\\")
                || p.contains("\\.qoder\\")
                || p.contains("\\.local\\bin\\") =>
        {
            Some("Qoder CLI")
        }
        "traex.exe"
            if p.contains("\\traecli\\bin\\")
                || p.contains("\\traecli\\releases\\")
                || p.contains("\\traecli\\current\\") =>
        {
            Some("TRAE CLI")
        }
        "traecli.exe"
            if p.contains("\\.trae\\")
                || p.contains("\\traecli\\")
                || p.contains("\\.local\\bin\\") =>
        {
            Some("TRAE CLI")
        }
        "iflow.exe" if p.contains("\\@iflow-ai\\iflow-cli\\") => Some("iFlow CLI"),
        "gemini.exe" if p.contains("\\node_modules\\@google\\gemini-cli\\") => Some("Gemini CLI"),
        "cursor-agent.exe" if p.contains("\\cursor-agent\\") => Some("Cursor Agent"),
        _ => None,
    }
}

fn child_of(owner: &Actor, name: &str, born: u64, pid: u32) -> Option<Actor> {
    let lower = name.to_lowercase();
    if born < owner.born
        || owner.lineage.len() >= 20
        || name.len() > 180
        || name.is_empty()
        || crate::providers::interactive_boundary(lower.strip_suffix(".exe").unwrap_or(&lower))
        || owner.lineage.iter().any(|(ancestor, _)| *ancestor == pid)
    {
        return None;
    }
    let mut lineage = owner.lineage.clone();
    lineage.push((pid, born));
    Some(Actor {
        born,
        root: owner.root,
        agent: owner.agent,
        lineage,
        chain: format!("{} → {}", owner.chain, name),
    })
}

/// Script interpreters can only establish origin with a packaged entry in
/// an installed module. Query only same-account runtime candidates.
fn script_root(pid: u32, born: u64, exe: &str) -> Option<&'static str> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    if !crate::providers::runtime(exe) || !crate::platform::same_account(pid) {
        return None;
    }
    let id = Pid::from_u32(pid);
    let mut sys = System::new().ok()?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_cmd(UpdateKind::Always),
    );
    let p = sys.process(id)?;
    if win::process(pid)?.1 != born {
        return None;
    }
    crate::providers::installed_script(exe, p.cmd())
}

fn identify(pid: u32, name: &str, expected: Option<u64>) -> Option<(&'static str, u64)> {
    let key = crate::model::normalized_exe(name);
    if !(crate::providers::runtime(&key) || crate::providers::builtin(&key, &[], false).is_some()) {
        return None;
    }
    let (path, born) = win::process(pid)?;
    if expected.is_some_and(|v| v != born) || !crate::platform::same_account(pid) {
        return None;
    }
    let agent = is_agent(&path).or_else(|| script_root(pid, born, &key))?;
    Some((agent, born))
}

fn existing(parent: u32) -> HashMap<u32, Actor> {
    discover(parent, |pid, name| identify(pid, name, None))
}

fn discover(
    parent: u32,
    mut resolve: impl FnMut(u32, &str) -> Option<(&'static str, u64)>,
) -> HashMap<u32, Actor> {
    let mut actors = HashMap::new();
    let mut nodes = Vec::new();
    let session_id = session(parent);
    if session_id.is_none() {
        return actors;
    }
    // SAFETY: enumerate process identity. Same-account runtime entry points are checked separately.
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return actors;
        }
        let handle = OwnedHandle::from_raw_handle(h.cast());
        let h = handle.as_raw_handle().cast();
        let mut item = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(h, &mut item);
        while more != 0 {
            let pid = item.th32ProcessID;
            if pid != parent && pid != std::process::id() && pid > 4 && session(pid) == session_id {
                let name = String::from_utf16_lossy(
                    &item.szExeFile[..item
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(item.szExeFile.len())],
                );
                if let Some((agent, born)) = resolve(pid, &name) {
                    actors.insert(
                        pid,
                        Actor {
                            born,
                            root: pid,
                            agent,
                            chain: name.clone(),
                            lineage: vec![(pid, born)],
                        },
                    );
                }
                nodes.push((pid, item.th32ParentProcessID, name));
            }
            more = Process32NextW(h, &mut item);
        }
    }
    for _ in 0..20 {
        let before = actors.len();
        for (pid, ppid, name) in &nodes {
            if !actors.contains_key(pid)
                && let Some(up) = actors.get(ppid)
                && let Some((_, born)) = win::process(*pid)
                && let Some(child) = child_of(up, name, born, *pid)
            {
                actors.insert(*pid, child);
            }
        }
        if before == actors.len() {
            break;
        }
    }
    actors
}

/// Desktop-only performance cache. The privileged collector always performs
/// its own identity checks and never accepts hints from the desktop.
#[derive(Default)]
pub(super) struct ToolTracker {
    roots: HashMap<(u32, u64), Option<&'static str>>,
}

impl ToolTracker {
    pub fn scan(&mut self) -> Vec<((u32, u64), &'static str)> {
        let mut next = HashMap::new();
        let tools = discover(std::process::id(), |pid, name| {
            let exe = crate::model::normalized_exe(name);
            if !crate::providers::runtime(&exe)
                && crate::providers::builtin(&exe, &[], false).is_none()
            {
                return None;
            }
            let (path, born) = win::process(pid)?;
            let key = (pid, born);
            // The process image cannot change for a given Windows creation time.
            // Cache only the label, never arguments, environments or a process handle.
            let agent = if let Some(found) = self.roots.get(&key) {
                *found
            } else if crate::platform::same_account(pid) {
                is_agent(&path).or_else(|| script_root(pid, born, &exe))
            } else {
                None
            };
            next.insert(key, agent);
            agent.map(|label| (label, born))
        });
        self.roots = next;
        tools
            .into_iter()
            .filter_map(|(pid, a)| {
                let leaf = a.chain.rsplit(" → ").next()?.to_ascii_lowercase();
                if a.root != pid
                    && matches!(
                        leaf.as_str(),
                        "cmd.exe"
                            | "powershell.exe"
                            | "pwsh.exe"
                            | "bash.exe"
                            | "python.exe"
                            | "node.exe"
                            | "uv.exe"
                            | "pip.exe"
                            | "cargo.exe"
                            | "git.exe"
                            | "winget.exe"
                    )
                {
                    Some(((pid, a.born), a.agent))
                } else {
                    None
                }
            })
            .collect()
    }
}

struct CreatedKey {
    path: String,
    stamp: u64,
    sequence: u64,
}

impl CreatedKey {
    fn observe(&mut self, stamp: u64, name: &str) -> Option<&str> {
        if stamp.checked_sub(self.stamp)? > 50_000_000 {
            return None;
        }
        if !name.is_empty() {
            if let Some(explicit) = new_key("", name) {
                if !super::keys::compatible_name(&self.path, &explicit) {
                    return None;
                }
                self.path = explicit;
            } else if !self.path.eq_ignore_ascii_case(&format!("REL\\{name}")) {
                return None;
            }
        }
        Some(&self.path)
    }
}

struct Context {
    #[cfg(debug_assertions)]
    diagnostics: Arc<std::sync::Mutex<Vec<String>>>,
    created_keys: HashMap<(u32, u64, u64), CreatedKey>,
    key_sequence: u64,
    registry_stats: Arc<[AtomicU64; 4]>,
    missing: HashMap<(u32, u64, u64), (String, u64)>,
    actors: HashMap<u32, Actor>,
    ignored: HashSet<u32>,
    session: Option<u32>,
    devices: Vec<(String, String)>,
    out: SyncSender<Box<Proof>>,
    dropped: Arc<AtomicU64>,
}

impl Context {
    fn new(parent: u32, out: SyncSender<Box<Proof>>, dropped: Arc<AtomicU64>) -> Self {
        let mut devices = Vec::new();
        for letter in b'A'..=b'Z' {
            let drive = format!("{}:", letter as char);
            let mut buffer = [0u16; 2048];
            // SAFETY: null-terminated drive string and fixed-size output buffer.
            let len = unsafe {
                QueryDosDeviceW(
                    wide(&drive).as_ptr(),
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                )
            };
            if len > 0 {
                let n = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
                let device = String::from_utf16_lossy(&buffer[..n]);
                if device.starts_with("\\Device\\HarddiskVolume") {
                    devices.push((device, drive))
                }
            }
        }
        Self {
            actors: existing(parent),
            ignored: HashSet::from([parent, std::process::id()]),
            session: session(parent),
            #[cfg(debug_assertions)]
            diagnostics: Default::default(),
            devices,
            out,
            dropped,
            registry_stats: Arc::new(std::array::from_fn(|_| AtomicU64::new(0))),
            missing: HashMap::new(),
            created_keys: HashMap::new(),
            key_sequence: crate::model::now_ms().saturating_mul(1_000_000),
        }
    }

    fn local_path(&self, raw: &str) -> Option<String> {
        let p = raw.strip_prefix(r"\??\").unwrap_or(raw);
        for (device, drive) in &self.devices {
            if let Some(end) = p.strip_prefix(device)
                && end.starts_with('\\')
            {
                return Some(format!("{drive}{end}"));
            }
            if p.starts_with(drive) && p.as_bytes().get(2) == Some(&b'\\') {
                return Some(p.into());
            }
        }
        None
    }

    fn event(&mut self, ev: &EVENT_RECORD) {
        let h = &ev.EventHeader;
        let source = |g: GUID| {
            h.ProviderId.data1 == g.data1
                && h.ProviderId.data2 == g.data2
                && h.ProviderId.data3 == g.data3
                && h.ProviderId.data4 == g.data4
        };
        let id = h.EventDescriptor.Id;
        let stamp = h.TimeStamp as u64;
        if stamp < WIN_EPOCH {
            return;
        }
        if source(PROCESSES) {
            if !matches!(id, 1 | 2) {
                return;
            }
            let Some(pid) = u32_prop(ev, "ProcessID") else {
                return;
            };
            let Some(born) = u64_prop(ev, "CreateTime") else {
                return;
            };
            if self.ignored.contains(&pid) {
                return;
            }
            if id == 2 {
                if self
                    .actors
                    .get(&pid)
                    .is_some_and(|owner| owner.born == born)
                {
                    self.actors.remove(&pid);
                }
                return;
            }
            self.actors.remove(&pid);
            if u32_prop(ev, "SessionID") != self.session || self.session.is_none() {
                return;
            }
            let Some(ppid) = u32_prop(ev, "ParentProcessID") else {
                return;
            };
            let Some(image) = string_prop(ev, "ImageName") else {
                return;
            };
            let name = image.rsplit('\\').next().unwrap_or("");
            if let Some((agent, _)) = identify(pid, name, Some(born)) {
                self.actors.insert(
                    pid,
                    Actor {
                        born,
                        root: pid,
                        agent,
                        chain: name.to_owned(),
                        lineage: vec![(pid, born)],
                    },
                );
            } else if let Some(up) = self.actors.get(&ppid)
                && let Some(actor) = child_of(up, name, born, pid)
            {
                // Execution is a usage hint only. The receiver cannot create
                // a new receipt from it and drops it without a verified match.
                if let Some(path) = self.local_path(&image)
                    && !path.to_lowercase().contains("\\windows\\")
                    && path.len() <= 8192
                    && !path.chars().any(char::is_control)
                {
                    let usage = Proof {
                        origin: Origin::KernelExecution,
                        at: (stamp - WIN_EPOCH) / 10_000,
                        agent: actor.agent.to_owned(),
                        pid: Some(pid),
                        root_pid: Some(actor.root),
                        chain: actor.chain.clone(),
                        path,
                        project: None,
                        registry_event: None,
                        verified_file: None,
                        lineage: actor.lineage.clone(),
                        values: vec![],
                        context: Default::default(),
                    };
                    if self.out.try_send(Box::new(usage)).is_err() {
                        self.dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
                self.actors.insert(pid, actor);
            }
            return;
        }
        let pid = h.ProcessId;
        let Some(owner) = self.actors.get(&pid) else {
            return;
        };
        if stamp < owner.born || self.ignored.contains(&pid) {
            return;
        }
        // If the same PID has a different live creation time, drop the stale event.
        if let Some((_, born)) = win::process(pid)
            && born != owner.born
        {
            return;
        }
        let mut created = stamp;
        let mut registry_event = None;
        let mut values = vec![];
        #[cfg(debug_assertions)]
        if source(REGISTRY)
            && matches!(id, 1 | 5)
            && let Some(name) = string_prop(ev, if id == 1 { "RelativeName" } else { "KeyName" })
            && name.to_ascii_lowercase().contains("deskyieldtest-")
        {
            let base = string_prop(ev, "BaseName").unwrap_or_default();
            let shape = |s: &str| {
                s.split('\\')
                    .map(|t| match t.to_ascii_lowercase().as_str() {
                        "" => "_",
                        "registry" => "registry",
                        "user" => "user",
                        "software" => "software",
                        "machine" => "machine",
                        s if s.starts_with("s-1-") => "sid",
                        s if s.starts_with("deskyieldtest-") => "fixture",
                        _ => "other",
                    })
                    .collect::<Vec<_>>()
                    .join("/")
            };
            if let Ok(mut d) = self.diagnostics.lock()
                && d.len() < 32
            {
                d.push(format!(
                    "{id} status={:?} disposition={:?} base={} name={} object={} size={:?}",
                    u32_prop(ev, "Status"),
                    u32_prop(ev, "Disposition"),
                    shape(&base),
                    shape(&name),
                    u64_prop(ev, "KeyObject").is_some(),
                    u32_prop(ev, "DataSize")
                ));
            }
        }
        let (origin, path) = if source(FILES) && id == 30 {
            let Some(raw) = string_prop(ev, "FileName") else {
                return;
            };
            let Some(path) = self.local_path(&raw) else {
                return;
            };
            (Origin::KernelFile, path)
        } else if source(REGISTRY) && id == 1 {
            self.registry_stats[0].fetch_add(1, Ordering::Relaxed);
            if u32_prop(ev, "Status") != Some(0) {
                return;
            }
            self.registry_stats[1].fetch_add(1, Ordering::Relaxed);
            let object = u64_prop(ev, "KeyObject")
                .filter(|v| *v != 0)
                .map(|handle| (pid, owner.born, handle));
            // A reopen can recycle an object. It cannot continue a prior creation.
            if let Some(k) = object {
                self.created_keys.remove(&k);
                self.missing.remove(&k);
            }
            let disposition = u32_prop(ev, "Disposition");
            if !fresh_key(Some(0), disposition) {
                return;
            }
            self.registry_stats[2].fetch_add(1, Ordering::Relaxed);
            let base = string_prop(ev, "BaseName").unwrap_or_default();
            let key = string_prop(ev, "RelativeName").unwrap_or_default();
            let Some(path) = key_path(&base, &key) else {
                if let Some(k) = object
                    && !key.is_empty()
                    && key.len() <= 1024
                {
                    if self.missing.len() >= 2048 {
                        self.missing.clear();
                    }
                    self.missing.insert(k, (key, stamp));
                }
                return;
            };
            self.key_sequence = self.key_sequence.wrapping_add(1);
            registry_event = Some(self.key_sequence);
            if let Some(k) = object {
                if self.created_keys.len() >= 4096 {
                    self.created_keys.clear()
                }
                self.created_keys.insert(
                    k,
                    CreatedKey {
                        path: path.clone(),
                        stamp,
                        sequence: self.key_sequence,
                    },
                );
            }
            self.registry_stats[3].fetch_add(1, Ordering::Relaxed);
            (Origin::KernelKey, path)
        } else if source(REGISTRY)
            && id == 5
            && (!self.missing.is_empty() || !self.created_keys.is_empty())
        {
            if u32_prop(ev, "Status") != Some(0) {
                return;
            }
            let Some(handle) = u64_prop(ev, "KeyObject") else {
                return;
            };
            let object = (pid, owner.born, handle);
            let mut origin = Origin::KernelValue;
            let path = if let Some((part, started)) = self.missing.remove(&object) {
                if stamp < started || stamp - started > 50_000_000 {
                    return;
                }
                let Some(name) = string_prop(ev, "KeyName") else {
                    return;
                };
                if !name.to_lowercase().ends_with(&format!(
                    "\\{}",
                    part.trim_start_matches('\\').to_lowercase()
                )) {
                    return;
                }
                let Some(path) = new_key("", &name) else {
                    return;
                };
                created = started;
                self.registry_stats[3].fetch_add(1, Ordering::Relaxed);
                self.key_sequence = self.key_sequence.wrapping_add(1);
                registry_event = Some(self.key_sequence);
                if self.created_keys.len() >= 4096 {
                    self.created_keys.clear()
                }
                self.created_keys.insert(
                    object,
                    CreatedKey {
                        path: path.clone(),
                        stamp: started,
                        sequence: self.key_sequence,
                    },
                );
                origin = Origin::KernelKey;
                path
            } else if let Some(key) = self.created_keys.get_mut(&object) {
                created = key.stamp;
                registry_event = Some(key.sequence);
                let reported = string_prop(ev, "KeyName").unwrap_or_default();
                let Some(path) = key.observe(stamp, &reported) else {
                    self.created_keys.remove(&object);
                    return;
                };
                path.to_owned()
            } else {
                return;
            };
            if let (Some(name), Some(kind), Some(bytes)) = (
                string_prop(ev, "ValueName"),
                u32_prop(ev, "Type"),
                u32_prop(ev, "DataSize"),
            ) {
                values.push(super::value_stamp(&name, kind, bytes));
            }
            (origin, path)
        } else {
            return;
        };
        if path.is_empty() || path.len() > 8192 || path.chars().any(char::is_control) {
            return;
        }
        let item = Proof {
            origin,
            agent: owner.agent.to_owned(),
            pid: Some(pid),
            root_pid: Some(owner.root),
            at: (created - WIN_EPOCH) / 10_000,
            path,
            chain: owner.chain.clone(),
            registry_event,
            verified_file: None,
            project: None,
            lineage: owner.lineage.clone(),
            values,
            context: Default::default(),
        };
        if self.out.try_send(Box::new(item)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn fresh_key(status: Option<u32>, disposition: Option<u32>) -> bool {
    status == Some(0) && disposition == Some(1)
}

// Real CreateKey events often omit the base handle's name. The successful
// REG_CREATED_NEW_KEY event still proves *creation*, but it cannot authorize
// an action on a guessed hive. Preserve exactly the relative path as read-only.
fn key_path(base: &str, key: &str) -> Option<String> {
    if let Some(full) = new_key(base, key) {
        return Some(full);
    }
    if !base.is_empty() || key.starts_with('\\') || key.is_empty() {
        return None;
    }
    let mut parts = key.split('\\');
    if !parts.next()?.eq_ignore_ascii_case("software") {
        return None;
    }
    let tail = parts.collect::<Vec<_>>();
    if tail.is_empty()
        || tail
            .iter()
            .any(|s| s.is_empty() || matches!(*s, "." | "..") || s.chars().any(char::is_control))
    {
        return None;
    }
    Some(format!("REL\\{key}"))
}

/// Keep only the user/machine Software branches. Never emit registry value contents.
fn new_key(base: &str, key: &str) -> Option<String> {
    let full = if key
        .trim_start_matches('\\')
        .to_ascii_lowercase()
        .starts_with("registry\\")
    {
        key.into()
    } else if key.is_empty() {
        base.into()
    } else {
        format!(
            "{}\\{}",
            base.trim_end_matches('\\'),
            key.trim_start_matches('\\')
        )
    };
    let mut parts = full.split('\\').filter(|v| !v.is_empty());
    if !parts.next()?.eq_ignore_ascii_case("registry") {
        return None;
    }
    let hive = match parts.next()?.to_ascii_lowercase().as_str() {
        "machine" => "HKLM".to_string(),
        "user" => {
            let sid = parts.next()?;
            if !sid.to_ascii_uppercase().starts_with("S-1-")
                || !sid[2..].bytes().all(|v| v.is_ascii_digit() || v == b'-')
            {
                return None;
            }
            format!("HKU\\{sid}")
        }
        _ => return None,
    };
    let start = parts.next()?;
    if !start.eq_ignore_ascii_case("software") {
        return None;
    }
    let rest = parts.collect::<Vec<_>>();
    if rest.is_empty() || rest.iter().any(|v| matches!(*v, "." | "..")) {
        return None;
    }
    Some(format!("{hive}\\{start}\\{}", rest.join("\\")))
}

unsafe extern "system" fn callback(rec: *mut EVENT_RECORD) {
    // SAFETY: ProcessTrace invokes this synchronously for a single consumer with the boxed
    // Context above. Catch all panics so none cross the FFI boundary.
    let _ = std::panic::catch_unwind(|| unsafe {
        if let Some(ev) = rec.as_ref()
            && let Some(ctx) = ev.UserContext.cast::<Context>().as_mut()
        {
            ctx.event(ev);
        }
    });
}

fn property(ev: &EVENT_RECORD, name: &str) -> Option<Vec<u8>> {
    let key = wide(name);
    let desc = PROPERTY_DATA_DESCRIPTOR {
        PropertyName: key.as_ptr() as u64,
        ArrayIndex: u32::MAX,
        Reserved: 0,
    };
    let mut n = 0u32;
    // SAFETY: TDH determines property offsets from the manifest. Bound allocation before copying.
    unsafe {
        if TdhGetPropertySize(ev, 0, null(), 1, &desc, &mut n) != 0 || n > 32_768 {
            return None;
        }
        let mut bytes = vec![0u8; n as usize];
        if n > 0 && TdhGetProperty(ev, 0, null(), 1, &desc, n, bytes.as_mut_ptr()) != 0 {
            return None;
        }
        Some(bytes)
    }
}
fn u32_prop(ev: &EVENT_RECORD, key: &str) -> Option<u32> {
    Some(u32::from_le_bytes(property(ev, key)?.try_into().ok()?))
}
fn u64_prop(ev: &EVENT_RECORD, key: &str) -> Option<u64> {
    Some(u64::from_le_bytes(property(ev, key)?.try_into().ok()?))
}
fn string_prop(ev: &EVENT_RECORD, key: &str) -> Option<String> {
    let buffer = property(ev, key)?;
    if !buffer.len().is_multiple_of(2) {
        return None;
    }
    let v: Vec<_> = buffer
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16(&v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn origin_is_not_a_process_name_guess() {
        assert!(is_agent(Path::new(r"C:\test\codex.exe")).is_none());
        for path in [
            r"C:\node_modules\@openai\codex-backup\codex.exe",
            r"C:\node_modules\@anthropic-ai\claude-code-demo\claude.exe",
            r"C:\Users\example\.codex\bin\copies\codex.exe",
        ] {
            assert!(is_agent(Path::new(path)).is_none());
        }
        assert_eq!(
            is_agent(Path::new(
                r"C:\node_modules\@anthropic-ai\claude-code-win32-x64\claude.exe"
            )),
            Some("Claude Code")
        );
        assert_eq!(
            is_agent(Path::new(
                r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1\app\resources\codex.exe"
            )),
            Some("Codex")
        );
        let agent = Actor {
            root: 9,
            born: 123,
            agent: "Codex",
            chain: "codex.exe".into(),
            lineage: vec![(9, 123)],
        };
        assert!(child_of(&agent, "windowsterminal.exe", 1200, 23).is_none());
        for name in [
            "TRAE CN.exe",
            "Notepad++.exe",
            "IDEA64.exe",
            "powershell_ise.exe",
            "Brave.exe",
            "Qoder.exe",
        ] {
            assert!(child_of(&agent, name, 1200, 23).is_none());
        }
        assert!(child_of(&agent, "python.exe", 1200, 9).is_none());
        assert!(child_of(&agent, "python.exe", 100, 23).is_none());
        assert!(child_of(&agent, "python.exe", 223, 23).is_some());
    }
    #[test]
    fn only_new_software_keys() {
        assert_eq!(
            new_key(r"\REGISTRY\USER\S-1-5-21-11\Software", "Trial").as_deref(),
            Some(r"HKU\S-1-5-21-11\Software\Trial")
        );
        assert_eq!(
            new_key("", r"\REGISTRY\MACHINE\SOFTWARE\Tool").as_deref(),
            Some(r"HKLM\SOFTWARE\Tool")
        );
        assert!(new_key("", "Tool").is_none());
    }
    #[test]
    fn relative_key_needs_matching_native_name_and_live_object() {
        let mut key = CreatedKey {
            path: r"REL\Software\Demo".into(),
            stamp: 110,
            sequence: 1,
        };
        assert_eq!(key.observe(111, ""), Some(r"REL\Software\Demo"));
        assert!(
            key.observe(109, r"\REGISTRY\MACHINE\SOFTWARE\Demo")
                .is_none()
        );
        assert!(
            key.observe(112, r"\REGISTRY\MACHINE\SOFTWARE\Other\Software\Demo")
                .is_none()
        );
        assert!(
            key.observe(113, r"\REGISTRY\MACHINE\SOFTWARE\Other")
                .is_none()
        );
        assert_eq!(
            key.observe(114, r"\REGISTRY\USER\S-1-5-21-11\SOFTWARE\Demo"),
            Some(r"HKU\S-1-5-21-11\SOFTWARE\Demo")
        );
        assert!(
            key.observe(115, r"\REGISTRY\MACHINE\SOFTWARE\Demo")
                .is_none()
        );
        assert!(key.observe(50_000_111, "").is_none());
    }
    #[test]
    fn replay_real_create_and_reopen_dispositions() {
        // Shape of the successful Windows 11 trace. Identity checks precede this filter.
        let creates = [(0, 1), (0, 1), (0, 1), (0, 2), (5, 1)];
        let rows: Vec<_> = creates
            .into_iter()
            .filter(|&(s, d)| fresh_key(Some(s), Some(d)))
            .filter_map(|_| key_path("", r"Software\DeskYieldTest-fixture"))
            .collect();
        assert_eq!(rows, vec![r"REL\Software\DeskYieldTest-fixture"; 3]);
        assert!(!fresh_key(Some(0), None));
        assert!(key_path("", r"Software\..\Other").is_none());
    }
}
