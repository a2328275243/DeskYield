//! Optional hard limits for Linux. Only use an explicitly delegated cgroup v2 directory.
use crate::model::MIB;
use std::{
    env, fs, io,
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);

pub struct Cgroup {
    dir: PathBuf,
    rate: u32,
}

impl Cgroup {
    pub fn prepare(cmd: &mut Command, rate: u32, memory_mib: u64) -> io::Result<Option<Self>> {
        let Some(root) = env::var_os("DESKYIELD_CGROUP_ROOT") else {
            return Ok(None);
        };
        let root = fs::canonicalize(root)?;
        if !root.starts_with("/sys/fs/cgroup") || !root.join("cgroup.controllers").is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let dir = root.join(format!(
            "deskyield-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        let mut cg = Self { dir, rate: 0 };
        cg.set_rate(rate)?;
        fs::write(cg.dir.join("memory.max"), (memory_mib * MIB).to_string())?;
        fs::write(cg.dir.join("pids.max"), "512")?;
        let writer = fs::OpenOptions::new()
            .write(true)
            .open(cg.dir.join("cgroup.procs"))?;
        // SAFETY: after fork no allocation or locks. "0" moves the calling child, not the GUI.
        unsafe {
            cmd.pre_exec(move || {
                if libc::write(writer.as_raw_fd(), b"0".as_ptr().cast(), 1) != 1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Some(cg))
    }

    pub fn set_rate(&mut self, rate: u32) -> io::Result<()> {
        if self.rate == rate {
            return Ok(());
        }
        let cores = std::thread::available_parallelism()
            .map(|v| v.get() as u64)
            .unwrap_or(1);
        let quota = (cores * u64::from(rate) * 10).max(1000);
        fs::write(self.dir.join("cpu.max"), format!("{quota} 100000"))?;
        self.rate = rate;
        Ok(())
    }
    pub fn peak_mib(&self) -> u64 {
        fs::read_to_string(self.dir.join("memory.peak"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
            .div_ceil(MIB)
    }
    pub fn members(&self) -> Vec<u32> {
        fs::read_to_string(self.dir.join("cgroup.procs"))
            .unwrap_or_default()
            .lines()
            .filter_map(|s| s.parse().ok())
            .collect()
    }
    pub fn stop(&self) {
        let _ = fs::write(self.dir.join("cgroup.kill"), "1");
    }
}
impl Drop for Cgroup {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.dir);
    }
}
