//! Observation and attribution only. Nothing discovered here can grant termination rights.
use crate::model::*;
#[cfg(windows)]
use netstat2::{
    AddressFamilyFlags as Af, ProtocolFlags as Proto, ProtocolSocketInfo as Socket, TcpState,
};
use std::collections::{HashMap, HashSet, VecDeque};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub struct Monitor {
    #[cfg(windows)]
    pub meter: crate::overhead::Meter,
    #[cfg(windows)]
    previous_cpu: (u64, u64),
    system: System,
    pub platform: PlatformInfo,
    pub rows: Vec<ProcessRow>,
    pub reading: Reading,
    pub ready: bool,
    last_seen: HashMap<(u32, u64), Seen>,
}

#[derive(Clone)]
struct Seen {
    since: u64,
    hot_count: u8,
    detached_at: Option<u64>,
}

#[derive(Clone, Debug)]
struct Source {
    pid: u32,
    parent: Option<u32>,
    name: String,
    agent: Option<String>,
    started: u64,
    elapsed: u64,
    cpu: f32,
    memory_mib: f64,
    private_mib: Option<f64>,
    alert: Option<u64>,
    worker: bool,
    agent_cli: bool,
}

use crate::providers::{builtin, compute_leaf, runtime};

#[cfg(windows)]
fn ports(_pids: &[u32]) -> Result<HashMap<u32, Vec<String>>, ()> {
    let mut result: HashMap<u32, Vec<String>> = HashMap::new();
    let sockets =
        netstat2::get_sockets_info(Af::IPV4 | Af::IPV6, Proto::TCP | Proto::UDP).map_err(|_| ())?;
    for sock in sockets {
        let label = match sock.protocol_socket_info {
            Socket::Tcp(t) if t.state == TcpState::Listen => format!("TCP {}", t.local_port),
            Socket::Udp(u) if u.local_port != 0 => format!("UDP {}", u.local_port),
            _ => continue,
        };
        for pid in sock.associated_pids {
            result.entry(pid).or_default().push(label.clone());
        }
    }
    for v in result.values_mut() {
        v.sort_unstable();
        v.dedup()
    }
    Ok(result)
}

#[cfg(target_os = "linux")]
fn ports(pids: &[u32]) -> Result<HashMap<u32, Vec<String>>, ()> {
    // /proc/net remains available on minimal kernels without the inet_diag module.
    // Enumerate descriptors only for process IDs in the visible agent tree.
    use std::fs;
    let mut sockets = HashMap::new();
    let mut readable = false;
    for (file, proto) in [
        ("tcp", "TCP"),
        ("tcp6", "TCP"),
        ("udp", "UDP"),
        ("udp6", "UDP"),
    ] {
        let Ok(text) = fs::read_to_string(format!("/proc/net/{file}")) else {
            continue;
        };
        readable = true;
        for line in text.lines().skip(1) {
            let cols: Vec<_> = line.split_ascii_whitespace().take(10).collect();
            if cols.len() < 10 || (proto == "TCP" && cols[3] != "0A") || cols[9] == "0" {
                continue;
            }
            if let Some((_, hex)) = cols[1].split_once(':')
                && let Ok(port) = u16::from_str_radix(hex, 16)
                && port > 0
            {
                sockets.insert(format!("socket:[{}]", cols[9]), format!("{proto} {port}"));
            }
        }
    }
    if !readable {
        return Err(());
    }
    let mut map = HashMap::new();
    for &pid in pids {
        let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        let mut found = Vec::new();
        for file in files.flatten() {
            if let Ok(path) = fs::read_link(file.path())
                && let Some(label) = path.to_str().and_then(|k| sockets.get(k))
            {
                found.push(label.clone());
            }
        }
        if !found.is_empty() {
            found.sort();
            found.dedup();
            map.insert(pid, found);
        }
    }
    Ok(map)
}

#[cfg(target_os = "macos")]
fn ports(_pids: &[u32]) -> Result<HashMap<u32, Vec<String>>, ()> {
    // macOS ships lsof. Do not require Xcode/libproc bindings in the distributable.
    let mut map = HashMap::new();
    for (proto, args) in [
        ("TCP", vec!["-nP", "-Fpn", "-iTCP", "-sTCP:LISTEN"]),
        ("UDP", vec!["-nP", "-Fpn", "-iUDP"]),
    ] {
        let output = std::process::Command::new("/usr/sbin/lsof")
            .args(args)
            .output()
            .map_err(|_| ())?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(());
        }
        parse_lsof(&String::from_utf8_lossy(&output.stdout), proto, &mut map);
    }
    Ok(map)
}

#[cfg(any(target_os = "macos", test))]
fn parse_lsof(text: &str, proto: &str, map: &mut HashMap<u32, Vec<String>>) {
    let mut pid = None;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse::<u32>().ok();
        }
        if let Some(id) = pid
            && let Some(address) = line.strip_prefix('n')
            && let Some(local) = address.split("->").next()
            && let Some(port) = local.rsplit(':').next().and_then(|p| p.parse::<u16>().ok())
            && port > 0
        {
            let label = format!("{proto} {port}");
            let entry = map.entry(id).or_default();
            if !entry.contains(&label) {
                entry.push(label)
            }
        }
    }
}

#[cfg(windows)]
fn candidate_pids(
    settings: &Settings,
    previous: &SeenMap,
    renderers: &mut Vec<u32>,
) -> Vec<sysinfo::Pid> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, System::Diagnostics::ToolHelp::*};
    let mut pids = HashSet::new();
    let mut webview = Vec::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut queue: VecDeque<u32> = previous.keys().map(|p| p.0).collect();
    let extra: HashSet<_> = settings
        .plugins
        .iter()
        .filter(|p| p.enabled)
        .flat_map(|p| p.manifest.executables.iter().map(|n| normalized_exe(n)))
        .collect();
    // Cheap names and parent IDs first. Avoid opening every process to look up
    // command lines, especially protected applications and paged-out games.
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let owned = OwnedHandle::from_raw_handle(handle.cast());
        let h = owned.as_raw_handle().cast();
        let mut proc = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut valid = Process32FirstW(h, &mut proc);
        while valid != 0 {
            let pid = proc.th32ProcessID;
            let n = proc
                .szExeFile
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(proc.szExeFile.len());
            let exe = normalized_exe(&String::from_utf16_lossy(&proc.szExeFile[..n]));
            if pid > 4 && pid != std::process::id() {
                children
                    .entry(proc.th32ParentProcessID)
                    .or_default()
                    .push(pid);
                if exe == "msedgewebview2" {
                    webview.push((pid, proc.th32ParentProcessID))
                }
                if builtin(&exe, &[], true).is_some() || extra.contains(&exe) || runtime(&exe) {
                    queue.push_back(pid);
                }
            }
            valid = Process32NextW(h, &mut proc);
        }
    }
    while let Some(pid) = queue.pop_front() {
        if pids.insert(pid)
            && let Some(kids) = children.get(&pid)
        {
            queue.extend(kids)
        }
    }
    for _ in 0..6 {
        let before = renderers.len();
        for &(pid, ppid) in &webview {
            if !renderers.contains(&pid)
                && (ppid == std::process::id() || renderers.contains(&ppid))
            {
                renderers.push(pid)
            }
        }
        if before == renderers.len() {
            break;
        }
    }
    pids.into_iter().map(sysinfo::Pid::from_u32).collect()
}

#[cfg(windows)]
fn cpu_ticks() -> (u64, u64) {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    let (mut i, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime);
    if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } == 0 {
        return (0, 0);
    }
    (ticks(i), ticks(k) + ticks(u))
}

fn refresh(s: &mut System, settings: &Settings, last: &SeenMap, renderers: &mut Vec<u32>) {
    s.refresh_memory();
    #[cfg(not(windows))]
    s.refresh_cpu_usage();
    #[cfg(windows)]
    let candidates = {
        let mut current = candidate_pids(settings, last, renderers);
        // sysinfo only prunes dead PIDs explicitly included in a partial refresh.
        // An unrelated short-lived interpreter is absent from last_seen, but
        // its old handle and command line must still be released on the next tick.
        current.extend(s.processes().keys().copied());
        current
    };
    #[cfg(windows)]
    let list = ProcessesToUpdate::Some(&candidates);
    #[cfg(not(windows))]
    let list = {
        let _ = (settings, last, renderers);
        ProcessesToUpdate::All
    };
    let what = ProcessRefreshKind::nothing()
        .with_memory()
        .with_cpu()
        .without_tasks()
        .with_exe(UpdateKind::OnlyIfNotSet);
    s.refresh_processes_specifics(list, true, what);
    let interpreters: Vec<_> = s
        .processes()
        .iter()
        .filter(|(_, p)| {
            p.cmd().is_empty() && runtime(&normalized_exe(&p.name().to_string_lossy()))
        })
        .map(|(id, _)| *id)
        .collect();
    if !interpreters.is_empty() {
        s.refresh_processes_specifics(
            ProcessesToUpdate::Some(&interpreters),
            false,
            ProcessRefreshKind::nothing()
                .without_tasks()
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
    }
}

impl Monitor {
    pub fn new(tray: bool) -> DyResult<Self> {
        let mut system = System::new().map_err(|e| format!("system|{e}"))?;
        #[cfg(windows)]
        let previous_cpu = cpu_ticks();
        #[cfg(windows)]
        system.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        refresh(
            &mut system,
            &Settings::default(),
            &HashMap::new(),
            &mut vec![],
        );
        let os = if cfg!(windows) {
            let ver = System::os_version().unwrap_or_default();
            let build = ver
                .split('.')
                .nth(2)
                .or_else(|| ver.split('.').next_back())
                .and_then(|x| x.parse::<u32>().ok())
                .unwrap_or(0);
            if build >= 22000 || ver.starts_with("11") {
                "Windows 11".into()
            } else {
                "Windows".into()
            }
        } else {
            System::name().unwrap_or_else(|_| std::env::consts::OS.into())
        };
        let platform = PlatformInfo {
            os,
            platform: std::env::consts::OS.into(),
            tray,
            arch: match std::env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                other => other,
            }
            .into(),
            cores: system.cpus().len().max(1),
            port_status: "pending".into(),
        };
        let reading = Reading {
            total_mib: system.total_memory() / MIB,
            used_mib: system.used_memory() / MIB,
            available_mib: system.available_memory() / MIB,
            ..Reading::default()
        };
        Ok(Self {
            system,
            platform,
            reading,
            rows: Vec::new(),
            ready: false,
            last_seen: HashMap::new(),
            #[cfg(windows)]
            previous_cpu,
            #[cfg(windows)]
            meter: Default::default(),
        })
    }

    pub fn measure(&mut self, settings: &Settings, include_ports: bool) {
        let mut renderers = Vec::new();
        refresh(&mut self.system, settings, &self.last_seen, &mut renderers);
        #[cfg(windows)]
        if let Some(id) = crate::platform::recovery_pid() {
            renderers.push(id);
        }
        #[cfg(windows)]
        self.meter.update(&renderers, !include_ports);
        #[cfg(windows)]
        let cpu = {
            let next = cpu_ticks();
            let idle = next.0.saturating_sub(self.previous_cpu.0);
            let total = next.1.saturating_sub(self.previous_cpu.1);
            self.previous_cpu = next;
            if total > 0 {
                100. * total.saturating_sub(idle) as f32 / total as f32
            } else {
                0.
            }
        };
        #[cfg(not(windows))]
        let cpu = self.system.global_cpu_usage();
        let s = &self.system;
        let at = now_ms();
        let mut data = HashMap::new();
        #[cfg(windows)]
        let mut trusted = HashSet::new();
        let active: HashMap<_, _> = settings
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| {
                p.manifest
                    .executables
                    .iter()
                    .map(|n| (normalized_exe(n), &p.manifest))
            })
            .collect();
        for (&pid, p) in s.processes() {
            let id = pid.as_u32();
            if id == 0 {
                continue;
            }
            let name = p.name().to_string_lossy().into_owned();
            let exe = normalized_exe(&name);
            let plugin = active.get(&exe);
            let desktop = exe == "chatgpt"
                && p.exe().is_some_and(|path| {
                    path.to_string_lossy()
                        .to_lowercase()
                        .contains("openai.codex")
                });
            let recognized = builtin(&exe, p.cmd(), desktop);
            #[cfg(windows)]
            let agent_cli = recognized.is_some()
                && (p.exe().and_then(crate::evidence::trace::is_agent).is_some()
                    || (runtime(&exe)
                        && crate::providers::installed_script(&exe, p.cmd()).is_some()));
            #[cfg(not(windows))]
            let agent_cli =
                recognized.is_some() && crate::providers::can_schedule_children(&exe, p.cmd());
            #[cfg(windows)]
            if recognized.is_some() {
                trusted.insert(id);
            }
            let agent = recognized
                .map(str::to_owned)
                .or_else(|| plugin.map(|p| p.name.clone()));
            data.insert(
                id,
                Source {
                    pid: id,
                    parent: p.parent().map(|n| n.as_u32()),
                    name,
                    agent,
                    started: p.start_time(),
                    elapsed: p.run_time(),
                    cpu: (p.cpu_usage() / self.platform.cores as f32).clamp(0., 100.),
                    memory_mib: p.memory() as f64 / MIB as f64,
                    // The pinned Windows sysinfo backend refreshes PrivateUsage
                    // with WorkingSetSize. Other targets report different VM
                    // concepts, so never label those as Windows private commit.
                    private_mib: if cfg!(windows) && p.virtual_memory() > 0 {
                        Some(p.virtual_memory() as f64 / MIB as f64)
                    } else {
                        None
                    },
                    worker: recognized.is_none() && plugin.is_none() && compute_leaf(&exe, p.cmd()),
                    agent_cli,
                    alert: plugin.and_then(|p| p.alert_mib),
                },
            );
        }
        let (mut rows, next) = attribute(&data, &self.last_seen, settings, at, std::process::id());
        #[cfg(windows)]
        crate::platform::mark_controllable(&mut rows, &trusted);
        let port_map = if include_ports && !rows.is_empty() {
            ports(&rows.iter().map(|r| r.pid).collect::<Vec<_>>())
        } else {
            Ok(HashMap::new())
        };
        self.platform.port_status = if !include_ports {
            "pending"
        } else if port_map.is_ok() {
            "ok"
        } else {
            "unavailable"
        }
        .into();
        let mut pmap = port_map.unwrap_or_default();
        for row in &mut rows {
            row.ports = pmap.remove(&row.pid).unwrap_or_default();
        }
        rows.sort_by_key(|r| (r.started, r.pid));
        let (commit_free_mib, commit_limit_mib) = crate::policy::commit_status();
        self.reading = Reading {
            at,
            commit_free_mib,
            commit_limit_mib,
            cpu: cpu.clamp(0., 100.),
            used_mib: s.used_memory() / MIB,
            total_mib: s.total_memory() / MIB,
            available_mib: s.available_memory() / MIB,
            agent_cpu: rows.iter().map(|r| r.cpu).sum::<f32>().min(100.),
            agent_mib: rows.iter().map(|r| r.memory_mib).sum::<f64>().round() as u64,
        };
        self.last_seen = next;
        self.rows = rows;
        self.ready = true;
    }
    pub fn reset_attribution(&mut self) {
        self.last_seen.clear();
    }
}

type SeenMap = HashMap<(u32, u64), Seen>;

// An IDE is also a terminal host. A compiler below a generic IDE or JSON
// plugin alone cannot authorize automatic changes to the user's own builds.
fn eligible_worker(p: &Source, parents: &HashMap<u32, u32>, data: &HashMap<u32, Source>) -> bool {
    if !p.worker {
        return false;
    }
    let mut id = p.pid;
    for _ in 0..32 {
        let Some(parent) = parents.get(&id).and_then(|v| data.get(v)) else {
            return false;
        };
        if parent.agent_cli {
            return true;
        }
        if parent.agent.is_some()
            || crate::providers::interactive_boundary(&normalized_exe(&parent.name))
        {
            return false;
        }
        id = parent.pid;
    }
    false
}

fn attribute(
    data: &HashMap<u32, Source>,
    previous: &SeenMap,
    settings: &Settings,
    at: u64,
    own_pid: u32,
) -> (Vec<ProcessRow>, SeenMap) {
    let mut queue = VecDeque::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut parents = HashMap::new();
    for p in data.values() {
        if let Some(pp) = p.parent.and_then(|pid| data.get(&pid))
            && pp.started <= p.started
            && pp.pid != p.pid
        {
            children.entry(pp.pid).or_default().push(p.pid);
            parents.insert(p.pid, pp.pid);
        }
        if p.agent.is_some() {
            queue.push_back(p.pid);
        }
    }
    let mut included = HashSet::new();
    while let Some(pid) = queue.pop_front() {
        if pid == own_pid || !included.insert(pid) {
            continue;
        }
        if let Some(kids) = children.get(&pid) {
            queue.extend(kids)
        }
    }
    for &(pid, started) in previous.keys() {
        if pid != own_pid && data.get(&pid).is_some_and(|p| p.started == started) {
            included.insert(pid);
        }
    }
    let mut next = HashMap::new();
    let mut rows = Vec::new();
    for &pid in &included {
        let Some(p) = data.get(&pid) else { continue };
        let key = (pid, p.started);
        let mut seen = previous.get(&key).cloned().unwrap_or(Seen {
            since: at,
            hot_count: 0,
            detached_at: None,
        });
        let mut alerts = Vec::new();
        let mut parent = parents.get(&pid).copied().filter(|x| included.contains(x));
        // A reported process graph can contain same-second cycles. Break them deterministically.
        if let Some(mut n) = parent {
            let mut path = HashSet::from([pid]);
            while let Some(&up) = parents.get(&n) {
                if !path.insert(n) {
                    parent = None;
                    break;
                }
                n = up;
            }
        }
        if p.agent.is_none() && parent.is_none() {
            let since = *seen.detached_at.get_or_insert(at);
            if at.saturating_sub(since) >= 30_000 && at.saturating_sub(seen.since) >= 30_000 {
                alerts.push("detached");
            }
        } else {
            seen.detached_at = None;
        }
        seen.hot_count = if p.cpu >= settings.alert_cpu as f32 {
            seen.hot_count.saturating_add(1)
        } else {
            0
        };
        if seen.hot_count >= 3 {
            alerts.push("cpu")
        }
        if p.memory_mib >= p.alert.unwrap_or(settings.alert_mib) as f64 {
            alerts.push("memory")
        }
        next.insert(key, seen);
        rows.push(ProcessRow {
            pid,
            parent,
            name: p.name.clone(),
            agent: p.agent.clone(),
            worker: parent.is_some() && eligible_worker(p, &parents, data),
            started: p.started,
            elapsed: p.elapsed,
            cpu: p.cpu,
            memory_mib: p.memory_mib,
            private_mib: p.private_mib,
            ports: vec![],
            alerts,
            control: None,
        });
    }
    (rows, next)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn proc(pid: u32, parent: u32, agent: bool) -> Source {
        Source {
            pid,
            parent: Some(parent),
            agent: agent.then(|| "AI".into()),
            started: pid as u64,
            name: "tool".into(),
            elapsed: 0,
            cpu: 82.,
            memory_mib: 120.,
            private_mib: None,
            alert: None,
            worker: false,
            agent_cli: false,
        }
    }
    #[test]
    #[cfg(windows)]
    #[ignore = "stdin-controlled child for process cache cleanup test"]
    fn temporary_runtime_fixture() {
        if std::env::var_os("DY_TEMPORARY_CHILD").is_some() {
            let mut input = String::new();
            let _ = std::io::stdin().read_line(&mut input);
        }
    }
    #[test]
    #[cfg(windows)]
    fn stale_unattributed_processes_are_dropped_on_next_refresh() {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "monitor::tests::temporary_runtime_fixture",
            ])
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .env("DY_TEMPORARY_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let id = sysinfo::Pid::from_u32(child.id());
        let mut sys = System::new().unwrap();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[id]),
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        assert!(sys.process(id).is_some());
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        refresh(&mut sys, &Settings::default(), &HashMap::new(), &mut vec![]);
        assert!(sys.process(id).is_none());
    }
    #[test]
    fn normal_ide_builds_are_not_eligible_for_automatic_pacing() {
        let mut data = HashMap::from([
            (1, proc(1, 0, true)),
            (2, proc(2, 1, false)),
            (3, proc(3, 2, false)),
        ]);
        data.get_mut(&3).unwrap().worker = true;
        let worker = |data: &_| {
            attribute(data, &HashMap::new(), &Settings::default(), 1, 800)
                .0
                .into_iter()
                .find(|p| p.pid == 3)
                .unwrap()
                .worker
        };
        assert!(!worker(&data));
        data.get_mut(&1).unwrap().agent_cli = true;
        assert!(worker(&data));
        data.get_mut(&2).unwrap().name = "WindowsTerminal.exe".to_string();
        assert!(!worker(&data));
    }
    #[test]
    fn private_commit_is_independent_and_never_inferred_from_residency() {
        let mut root = proc(8, 1, true);
        root.private_mib = Some(247.5);
        let rows = attribute(
            &HashMap::from([(8, root), (9, proc(9, 8, false))]),
            &HashMap::new(),
            &Settings::default(),
            5,
            123,
        )
        .0;
        let parent = rows.iter().find(|p| p.pid == 8).unwrap();
        assert_eq!(parent.memory_mib, 120.);
        assert_eq!(parent.private_mib, Some(247.5));
        let child = rows.iter().find(|p| p.pid == 9).unwrap();
        assert!(
            serde_json::to_value(child)
                .unwrap()
                .get("privateMib")
                .is_none()
        );
    }
    #[test]
    fn exact_entrypoint() {
        assert_eq!(
            builtin(
                "node",
                &[
                    "node".into(),
                    "C:\\npm\\@openai\\codex\\bin\\codex.js".into()
                ],
                false
            ),
            Some("Codex")
        );
        assert_eq!(
            builtin(
                "node",
                &[
                    "node".into(),
                    "other.js".into(),
                    "@openai/codex/bin/codex.js".into()
                ],
                false
            ),
            None
        );
        assert_eq!(
            builtin(
                "node",
                &["node".into(), "-e".into(), "claude".into()],
                false
            ),
            None
        );
        assert_eq!(builtin("chatgpt", &[], false), None);
    }
    #[test]
    fn does_not_claim_random_processes_or_self() {
        let data = HashMap::from([
            (1, proc(1, 0, true)),
            (2, proc(2, 1, false)),
            (3, proc(3, 2, false)),
            (4, proc(4, 0, false)),
            (5, proc(5, 3, false)),
            (6, proc(6, 5, false)),
        ]);
        let (rows, _) = attribute(&data, &HashMap::new(), &Settings::default(), 1, 5);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.iter().find(|p| p.pid == 2).unwrap().parent, Some(1));
    }
    #[test]
    fn parent_age_and_pid_reuse() {
        let mut data = HashMap::from([
            (5, proc(5, 0, true)),
            (2, proc(2, 5, false)),
            (6, proc(6, 5, false)),
        ]);
        let run = |data: &_, seen: &_, at| attribute(data, seen, &Settings::default(), at, 500);
        let (rows, seen) = run(&data, &HashMap::new(), 0);
        assert_eq!(rows.len(), 2);
        data.remove(&5);
        let (_, seen) = run(&data, &seen, 2000);
        let (rows, seen) = run(&data, &seen, 33000);
        assert_eq!(rows[0].alerts, vec!["detached", "cpu"]);
        data.get_mut(&6).unwrap().started += 1;
        assert!(run(&data, &seen, 34000).0.is_empty());
    }
    #[test]
    fn lsof_output_keeps_only_local_ports() {
        let mut map = HashMap::new();
        parse_lsof(
            "p21\nn[::1]:8080\nn*:8080\np32\nn127.0.0.1:123->192.0.2.1:443",
            "TCP",
            &mut map,
        );
        assert_eq!(map[&21], ["TCP 8080"]);
        assert_eq!(map[&32], ["TCP 123"]);
    }
    #[test]
    fn listening_port_maps_to_the_current_process() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = format!("TCP {}", server.local_addr().unwrap().port());
        assert!(
            ports(&[std::process::id()])
                .unwrap()
                .get(&std::process::id())
                .is_some_and(|set| set.contains(&tcp))
        );
    }
}
