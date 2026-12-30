//! Manual Windows validation. "preflight" requests no elevation. "live" asks
//! Windows once, and requires a second writer that is a real, recognized AI CLI.
#[cfg(windows)]
fn other_key(token: &str) {
    use windows_sys::Win32::System::Registry::*;
    let name: Vec<u16> = format!("Software\\DeskYieldTest-{token}-control")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut h = std::ptr::null_mut();
    let mut created = 0;
    // SAFETY: a volatile, empty, unique test leaf. Only remove the key if we just created it.
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            name.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_VOLATILE,
            KEY_READ,
            std::ptr::null(),
            &mut h,
            &mut created,
        ) == 0
        {
            RegCloseKey(h);
            if created == REG_CREATED_NEW_KEY {
                let key = name;
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(15));
                    RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr());
                });
            }
        }
    }
}
#[cfg(windows)]
fn main() {
    use deskyield::evidence::{maybe_worker, win::Capture};
    use std::{
        env, fs,
        path::PathBuf,
        thread,
        time::{Duration, Instant},
    };
    if maybe_worker() {
        return;
    }
    let args: Vec<_> = env::args().collect();
    assert!(args.len() == 4 && matches!(args[1].as_str(), "live" | "preflight"));
    let token = &args[3];
    assert!(token.len() == 32 && token.bytes().all(|x| x.is_ascii_hexdigit()));
    let root = PathBuf::from(&args[2]);
    assert!(root.is_absolute() && root.ends_with(token) && !root.exists());
    fs::create_dir(&root).unwrap();
    fs::write(root.join("old.txt"), "control").unwrap();
    let mut c = Capture::default();
    c.start(args[1] == "live").unwrap();
    let start = Instant::now();
    let mut ready = None;
    let mut seen = vec![];
    while start.elapsed() < Duration::from_secs(220) {
        for p in c.drain() {
            if p.path.to_ascii_lowercase().contains(token) {
                let short = p
                    .path
                    .to_ascii_lowercase()
                    .rsplit(token)
                    .next()
                    .unwrap_or("")
                    .to_string();
                println!(
                    "{:?} {} • {} • {} • data {:?}",
                    p.origin,
                    p.agent,
                    p.chain,
                    short,
                    p.values.iter().map(|v| v.bytes).collect::<Vec<_>>()
                );
                seen.push(short);
            }
        }
        if c.info.status == "on" && ready.is_none() {
            println!("CONNECTED {:?}", c.info);
            thread::sleep(Duration::from_millis(800));
            fs::write(root.join("normal.txt"), "external").unwrap();
            other_key(token);
            fs::write(root.join("ready"), "ready").unwrap();
            ready = Some(Instant::now());
        }
        if c.info.status == "error" || ready.is_some_and(|t| t.elapsed() > Duration::from_secs(24))
        {
            break;
        }
        thread::sleep(Duration::from_millis(80));
    }
    println!("FINAL {:?}", c.info);
    c.stop();
    println!("SEEN={seen:?}");
    fs::write(root.join("done"), "done").unwrap();
}
#[cfg(not(windows))]
fn main() {}
