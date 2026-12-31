//! Native Windows enforcement. Job handles authorize managed operations. External
//! actions additionally require user, identity and scope validation.
mod external;
use crate::model::{Activity, MIB};
pub(crate) use external::recovery::{maybe_worker as recovery_worker, pid as recovery_pid};
pub use external::{ExternalManager, mark_controllable, same_account};
use std::{
    io,
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::{ChildExt, CommandExt},
    },
    path::Path,
    process::{Child, Command, ExitStatus},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    System::{JobObjects::*, SystemInformation::GetTickCount, Threading::*},
    UI::{
        Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        WindowsAndMessaging::*,
    },
};

const MAX_MEMBERS: usize = 256;

pub struct Job {
    handle: OwnedHandle,
    child: Child,
    rate: u32,
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle().cast()
}

/// Read back both control flags and the cycle rate on our own job. A zero
/// flag disables scheduling limits. The 100% fallback also releases capacity.
fn rate_confirmed(handle: &OwnedHandle, expected: Option<u32>) -> bool {
    let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
    // SAFETY: the output structure matches this information class. Only
    // interpret CpuRate when both the enable and hard-cap flags are present.
    unsafe {
        if QueryInformationJobObject(
            raw(handle),
            JobObjectCpuRateControlInformation,
            (&mut info as *mut JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast(),
            size_of_val(&info) as u32,
            null_mut(),
        ) == 0
        {
            return false;
        }
        if info.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE == 0 {
            return expected.is_none();
        }
        info.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP != 0
            && info.Anonymous.CpuRate == expected.unwrap_or(10_000)
    }
}

/// CPU rates are hundredths of one percent of all machine cycles.
fn set_rate(handle: &OwnedHandle, rate: u32) -> io::Result<()> {
    if !(1..=10_000).contains(&rate) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "CPU rate"));
    }
    let info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
        ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
        Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: rate },
    };
    // SAFETY: handle is our live anonymous job. The buffer type and length match the info class.
    unsafe {
        check(SetInformationJobObject(
            raw(handle),
            JobObjectCpuRateControlInformation,
            (&info as *const JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast(),
            size_of_val(&info) as u32,
        ))
    }
}

impl Job {
    pub fn spawn(
        mut command: Command,
        rate: u32,
        memory_mib: u64,
        console: bool,
    ) -> io::Result<Self> {
        let mem = usize::try_from(memory_mib.saturating_mul(MIB))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "memory limit"))?;
        // SAFETY: no name and no inheritable handle. OwnedHandle closes the only handle on drop.
        let handle = unsafe {
            let h = CreateJobObjectW(null(), null());
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(h.cast())
        };
        let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_JOB_MEMORY
                    | JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
                ActiveProcessLimit: MAX_MEMBERS as u32,
                ..Default::default()
            },
            JobMemoryLimit: mem,
            ..Default::default()
        };
        // SAFETY: valid handle, exact typed buffer and size for this information class.
        unsafe {
            check(SetInformationJobObject(
                raw(&handle),
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&info) as u32,
            ))?
        };
        set_rate(&handle, rate)?;
        if !rate_confirmed(&handle, Some(rate)) {
            return Err(io::Error::other(
                "Windows did not confirm the CPU cycle budget",
            ));
        }
        // The child must not execute even one instruction before the job limits are installed.
        command.creation_flags(
            CREATE_SUSPENDED
                | if console {
                    CREATE_NEW_CONSOLE
                } else {
                    CREATE_NO_WINDOW
                },
        );
        let mut child = command.spawn()?;
        // SAFETY: process and thread handles are borrowed from this live Child only.
        let attached = unsafe {
            check(AssignProcessToJobObject(
                raw(&handle),
                child.as_raw_handle().cast(),
            ))
            .and_then(|_| {
                if ResumeThread(child.main_thread_handle().as_raw_handle().cast()) == u32::MAX {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            })
        };
        if let Err(e) = attached {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(Self {
            handle,
            child,
            rate,
        })
    }

    pub fn limit(&mut self, rate: u32) -> io::Result<()> {
        if rate != self.rate {
            set_rate(&self.handle, rate)?;
            if !rate_confirmed(&self.handle, Some(rate)) {
                return Err(io::Error::other(
                    "Windows did not confirm the CPU cycle budget",
                ));
            }
            self.rate = rate;
        }
        Ok(())
    }
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    pub fn backend(&self) -> &'static str {
        "windowsJob"
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }
    pub fn stop(&mut self) -> io::Result<()> {
        // SAFETY: this job can contain only descendants of the process we launched.
        unsafe { check(TerminateJobObject(raw(&self.handle), 1))? }
        self.child.wait().map(|_| ())
    }

    pub fn peak_mib(&self) -> u64 {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: exact typed output buffer, valid for the call.
        let ok = unsafe {
            QueryInformationJobObject(
                raw(&self.handle),
                JobObjectExtendedLimitInformation,
                (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&info) as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            0
        } else {
            (info.PeakJobMemoryUsed as u64).div_ceil(MIB)
        }
    }

    pub fn members(&self) -> Vec<u32> {
        #[repr(C)]
        struct Pids {
            assigned: u32,
            count: u32,
            ids: [usize; MAX_MEMBERS],
        }
        let mut p = Pids {
            assigned: 0,
            count: 0,
            ids: [0; MAX_MEMBERS],
        };
        // SAFETY: this C layout is JOBOBJECT_BASIC_PROCESS_ID_LIST with room for all job members.
        let ok = unsafe {
            QueryInformationJobObject(
                raw(&self.handle),
                JobObjectBasicProcessIdList,
                (&mut p as *mut Pids).cast(),
                size_of_val(&p) as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return vec![self.id()];
        }
        p.ids[..(p.count as usize).min(MAX_MEMBERS)]
            .iter()
            .map(|n| *n as u32)
            .collect()
    }
}

fn image_name(pid: u32) -> Option<String> {
    // SAFETY: only query limited information. The OS returns UTF-16 code units in a bounded buffer.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(handle.cast());
        let mut buffer = [0u16; 2048];
        let mut len = buffer.len() as u32;
        if QueryFullProcessImageNameW(raw(&handle), 0, buffer.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        Path::new(&path)
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
    }
}

pub fn activity() -> Activity {
    // SAFETY: system-owned window handle is used only for synchronous read-only calls.
    // Do not inspect titles or keyboard input. GetLastInputInfo returns time only.
    unsafe {
        let mut last = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let idle_secs = (GetLastInputInfo(&mut last) != 0)
            .then(|| u64::from(GetTickCount().wrapping_sub(last.dwTime)) / 1000);
        let mut result = Activity {
            idle_secs,
            ..Default::default()
        };
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || hwnd == GetShellWindow() || hwnd == GetDesktopWindow() {
            return result;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        result.foreground = image_name(pid);
        if pid == std::process::id()
            || result
                .foreground
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"))
            || IsZoomed(hwnd) != 0
            || IsIconic(hwnd) != 0
        {
            return result;
        }
        let mut bounds = RECT::default();
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !monitor.is_null()
            && GetMonitorInfoW(monitor, &mut mi) != 0
            && GetWindowRect(hwnd, &mut bounds) != 0
        {
            let m = mi.rcMonitor;
            result.fullscreen = bounds.left <= m.left
                && bounds.top <= m.top
                && bounds.right >= m.right
                && bounds.bottom >= m.bottom;
        }
        result
    }
}
