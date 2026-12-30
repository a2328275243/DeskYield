//! Low-overhead Windows counters for the controller and its own renderer tree.
//! Reuse the monitor's process-name snapshot. Never include managed workloads.
use crate::{evidence::Overhead, model::MIB};
use serde::Serialize;
use std::{collections::HashMap, os::windows::io::FromRawHandle, time::Instant};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{ProcessStatus::*, Threading::*},
};

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    #[serde(skip)]
    previous: HashMap<(u32, u64), u64>,
    #[serde(skip)]
    start: Option<Instant>,
    pub current: Overhead,
    pub last_tray: Option<Overhead>,
}

fn counters(pid: u32) -> Option<(u64, u64, usize)> {
    // SAFETY: no inspection of memory contents. Only process time and private byte counters.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let _handle = std::os::windows::io::OwnedHandle::from_raw_handle(h.cast());
        let mut memory = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        if K32GetProcessMemoryInfo(
            h,
            (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            memory.cb,
        ) == 0
        {
            return None;
        }
        let (mut created, mut exit, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if GetProcessTimes(h, &mut created, &mut exit, &mut k, &mut u) == 0 {
            return None;
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime);
        Some((ticks(created), ticks(k) + ticks(u), memory.PrivateUsage))
    }
}
impl Meter {
    pub fn measure(&mut self, renderers: &[u32]) -> Overhead {
        let now = Instant::now();
        let mut next = HashMap::new();
        let mut cpu = 0;
        let mut memory = 0usize;
        for pid in std::iter::once(std::process::id()).chain(renderers.iter().copied()) {
            let Some((born, ticks, private)) = counters(pid) else {
                continue;
            };
            let key = (pid, born);
            if let Some(old) = self.previous.get(&key) {
                cpu += ticks.saturating_sub(*old);
            }
            next.insert(key, ticks);
            memory = memory.saturating_add(private);
        }
        let seconds = self
            .start
            .replace(now)
            .map(|t| now.duration_since(t).as_secs_f64())
            .unwrap_or_default();
        self.previous = next;
        let cores = unsafe { GetActiveProcessorCount(u16::MAX) }.max(1);
        Overhead {
            private_mib: memory as f64 / MIB as f64,
            cpu: if seconds > 0. {
                (cpu as f64 / (100000.0 * seconds * f64::from(cores))).clamp(0., 100.)
            } else {
                0.
            },
            instances: self.previous.len() as u16,
            incomplete: self.previous.len() != renderers.len() + 1,
        }
    }
    pub fn update(&mut self, renderers: &[u32], tray: bool) {
        self.current = self.measure(renderers);
        if tray && renderers.is_empty() {
            self.last_tray = Some(self.current.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn controller_excludes_workloads_and_reports_private_memory() {
        let mut meter = Meter::default();
        meter.update(&[], true);
        assert_eq!(meter.current.instances, 1);
        assert!(meter.current.private_mib > 0.);
        assert!(!meter.current.incomplete);
        assert!(meter.last_tray.is_some());
    }
}
