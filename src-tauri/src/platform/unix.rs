//! Unix process-group fallback. Linux also accepts a delegated cgroup v2 subtree.
//! Only the group created by this launcher can receive signals. Keep the leader
//! waitable until the controller has stopped so its numeric id cannot be reused.
use crate::model::Activity;
use std::{
    io,
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

#[cfg(target_os = "linux")]
use super::linux::Cgroup;

struct DutyCycle {
    rate: Arc<AtomicU32>,
    worker: Option<thread::JoinHandle<()>>,
}

fn signal(pid: u32, sig: i32) -> io::Result<()> {
    if pid <= 1 || pid > i32::MAX as u32 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: pgid is always that of an unreaped child started with process_group(0).
    if unsafe { libc::killpg(pid as i32, sig) } != 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ESRCH) {
            return Err(e);
        }
    }
    Ok(())
}

impl DutyCycle {
    fn start(pid: u32, value: u32) -> io::Result<Self> {
        let rate = Arc::new(AtomicU32::new(value));
        let r = rate.clone();
        let worker = thread::Builder::new()
            .name("dy-budget".into())
            .spawn(move || {
                loop {
                    let cpu = r.load(Ordering::Acquire);
                    if cpu == 0 {
                        break;
                    }
                    if cpu >= 10_000 {
                        thread::park();
                        continue;
                    }
                    let active = u64::from(cpu) * 10;
                    thread::park_timeout(Duration::from_micros(active));
                    if r.load(Ordering::Acquire) != cpu {
                        continue;
                    }
                    if signal(pid, libc::SIGSTOP).is_err() {
                        break;
                    }
                    thread::park_timeout(Duration::from_micros(100_000 - active));
                    let _ = signal(pid, libc::SIGCONT);
                }
            })?;
        Ok(Self {
            rate,
            worker: Some(worker),
        })
    }
    fn set(&self, rate: u32) {
        if self.rate.swap(rate, Ordering::AcqRel) != rate
            && let Some(w) = &self.worker
        {
            w.thread().unpark();
        }
    }
}

impl Drop for DutyCycle {
    fn drop(&mut self) {
        self.set(0);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

pub struct Job {
    child: Child,
    status: Option<ExitStatus>,
    duty: Option<DutyCycle>,
    #[cfg(target_os = "linux")]
    group: Option<Cgroup>,
}

impl Job {
    pub fn spawn(
        mut command: Command,
        rate: u32,
        memory_mib: u64,
        _console: bool,
    ) -> io::Result<Self> {
        command.process_group(0);
        #[cfg(target_os = "linux")]
        let group = Cgroup::prepare(&mut command, rate, memory_mib)?;
        #[cfg(not(target_os = "linux"))]
        let _ = memory_mib;
        let mut child = command.spawn()?;
        #[cfg(target_os = "linux")]
        let need_duty = group.is_none();
        #[cfg(not(target_os = "linux"))]
        let need_duty = true;
        let duty = if need_duty {
            match DutyCycle::start(child.id(), rate) {
                Ok(d) => Some(d),
                Err(e) => {
                    let _ = signal(child.id(), libc::SIGKILL);
                    let _ = child.wait();
                    return Err(e);
                }
            }
        } else {
            None
        };
        Ok(Self {
            child,
            duty,
            status: None,
            #[cfg(target_os = "linux")]
            group,
        })
    }
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    pub fn backend(&self) -> &'static str {
        #[cfg(target_os = "linux")]
        if self.group.is_some() {
            return "cgroup";
        }
        "processGroup"
    }
    pub fn limit(&mut self, rate: u32) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(g) = &mut self.group {
            return g.set_rate(rate);
        }
        if let Some(d) = &self.duty {
            d.set(rate)
        }
        Ok(())
    }
    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.status.is_some() {
            return Ok(self.status);
        }
        // SAFETY: waitid fills siginfo_t and WNOWAIT leaves the group leader unreaped.
        let ended = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let result = libc::waitid(
                libc::P_PID,
                self.id() as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            );
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "macos")]
            let pid = info.si_pid;
            #[cfg(not(target_os = "macos"))]
            let pid = info.si_pid();
            pid > 0
        };
        if ended {
            self.stop()?
        }
        Ok(self.status)
    }
    pub fn stop(&mut self) -> io::Result<()> {
        if self.status.is_none() {
            self.duty.take();
            #[cfg(target_os = "linux")]
            if let Some(g) = &self.group {
                g.stop();
            }
            signal(self.id(), libc::SIGKILL)?;
            self.status = Some(self.child.wait()?);
        }
        Ok(())
    }
    pub fn peak_mib(&self) -> u64 {
        #[cfg(target_os = "linux")]
        if let Some(g) = &self.group {
            return g.peak_mib();
        }
        0
    }
    pub fn members(&self) -> Vec<u32> {
        #[cfg(target_os = "linux")]
        if let Some(g) = &self.group {
            return g.members();
        }
        vec![self.id()]
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn output(exe: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(exe).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
}

#[cfg(target_os = "linux")]
pub fn activity() -> Activity {
    let mut a = Activity::default();
    // Wayland intentionally has no universal foreground-window API.
    if std::env::var_os("DISPLAY").is_none() {
        return a;
    }
    a.idle_secs = output("/usr/bin/xprintidle", &[])
        .and_then(|v| v.parse::<u64>().ok())
        .map(|v| v / 1000);
    if let Some(line) = output("/usr/bin/xprop", &["-root", "_NET_ACTIVE_WINDOW"])
        && let Some(id) = line
            .split_whitespace()
            .last()
            .filter(|id| id.starts_with("0x") && *id != "0x0")
        && let Some(props) = output(
            "/usr/bin/xprop",
            &["-id", id, "_NET_WM_PID", "_NET_WM_STATE"],
        )
    {
        a.fullscreen = props.contains("_NET_WM_STATE_FULLSCREEN");
        if let Some(pid) = props
            .lines()
            .next()
            .and_then(|s| s.split_whitespace().last())
            .and_then(|s| s.parse::<u32>().ok())
        {
            a.foreground = std::fs::read_link(format!("/proc/{pid}/exe"))
                .ok()
                .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()));
        }
    }
    a
}

#[cfg(target_os = "macos")]
pub fn activity() -> Activity {
    let foreground = output("/usr/bin/lsappinfo", &["front"])
        .and_then(|id| output("/usr/bin/lsappinfo", &["info", "-only", "name", &id]))
        .and_then(|v| {
            v.split_once('=')
                .map(|(_, name)| name.trim().trim_matches('"').to_owned())
        });
    let idle_secs = output("/usr/sbin/ioreg", &["-c", "IOHIDSystem", "-d", "1", "-r"])
        .and_then(|s| {
            s.lines()
                .find(|l| l.contains("\"HIDIdleTime\""))
                .and_then(|l| l.split_whitespace().last()?.parse::<u64>().ok())
        })
        .map(|n| n / 1_000_000_000);
    Activity {
        foreground,
        idle_secs,
        fullscreen: false,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn activity() -> Activity {
    Activity::default()
}
