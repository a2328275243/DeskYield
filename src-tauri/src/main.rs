#![cfg_attr(
    all(windows, feature = "desktop", not(debug_assertions)),
    windows_subsystem = "windows"
)]
fn main() {
    if deskyield::evidence::maybe_worker() {
        return;
    }
    if deskyield::platform::child_mode() {
        return;
    }
    #[cfg(feature = "desktop")]
    deskyield::desktop::run();
    #[cfg(not(feature = "desktop"))]
    eprintln!("Enable the desktop feature to launch DeskYield.");
}
