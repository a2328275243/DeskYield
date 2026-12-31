#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

/// Only a fixed, short-lived built-in CPU probe. No user-supplied executable,
/// shell, argument list or working directory is accepted by the IPC.
pub fn child_mode() -> bool {
    #[cfg(windows)]
    if windows::recovery_worker() {
        return true;
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--dy-probe")
    {
        crate::benchmark::run_probe();
        return true;
    }
    false
}
