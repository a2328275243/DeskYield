//! Operate on one concrete file, never a recursively discovered directory. The
//! ordinary desktop process owns these operations; the event collector cannot call them.
use crate::model::DyResult;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub identity: String,
    pub length: u64,
    pub allocation: u64,
    pub modified: String,
    pub created: u64,
    pub protected: bool,
}

pub fn safe_path(path: &Path) -> DyResult<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|v| matches!(v, Component::ParentDir | Component::CurDir))
        || path.file_name().is_none()
        || path.as_os_str().len() > 8192
    {
        return Err("unsafePath".into());
    }
    #[cfg(windows)]
    {
        let text = path.to_str().ok_or("unsafePath")?;
        let bytes = text.as_bytes();
        if bytes.len() < 4
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'/' | b'\\')
            || text[2..].contains(':')
            || text.split(['\\', '/']).any(|s| s.ends_with([' ', '.']))
        {
            return Err("unsafePath".into());
        }
    }
    for p in path.ancestors().skip(1) {
        let info = fs::symlink_metadata(p).map_err(|_| "missingArtifact")?;
        if !info.is_dir() || info.file_type().is_symlink() {
            return Err("unsafePath".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 {
                return Err("unsafePath".into());
            }
        }
    }
    Ok(())
}

fn is_protected(path: &Path) -> bool {
    let path = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let name = path.rsplit('/').next().unwrap_or("");
    let forbidden = [
        "/.git/",
        "/.ssh/",
        "/.gnupg/",
        "/.aws/",
        "/windows/",
        "/program files/",
        "/program files (x86)/",
        "/programdata/",
        "/system volume information/",
        "/app.deskyield.desktop/",
        "/etc/",
        "/usr/",
        "/system/library/",
    ];
    forbidden.iter().any(|k| path.contains(k))
        || name.starts_with(".env")
        || name.ends_with(".pem")
        || matches!(
            name,
            "credentials"
                | "auth.json"
                | "id_rsa"
                | "id_ed25519"
                | "credentials.json"
                | "config.toml"
                | "history.jsonl"
        )
}

#[cfg(windows)]
fn open(path: &Path, editing: bool) -> DyResult<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let access = FILE_READ_ATTRIBUTES | if editing { DELETE } else { 0 };
    let sharing = if editing {
        FILE_SHARE_READ
    } else {
        FILE_SHARE_READ | FILE_SHARE_DELETE | FILE_SHARE_WRITE
    };
    fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(sharing)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "missingArtifact".into()
            } else {
                format!("fileInUse|{e}")
            }
        })
}

#[cfg(unix)]
fn open(path: &Path, _editing: bool) -> DyResult<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "missingArtifact".into()
            } else {
                format!("fileInUse|{e}")
            }
        })
}

fn inspect_handle(f: &File, path: &Path) -> DyResult<Stamp> {
    let m = f.metadata().map_err(|_| "missingArtifact")?;
    if !m.is_file() || m.file_type().is_symlink() {
        return Err("unsafePath".into());
    }
    let created = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |v| v.as_millis() as u64);
    #[cfg(target_os = "linux")]
    let created = if created > 0 {
        created
    } else {
        // musl std::fs metadata may omit the birth time even when statx on
        // this exact file descriptor can report it. Never substitute mtime.
        use rustix::fs::{AtFlags, StatxFlags, statx};
        statx(f, "", AtFlags::EMPTY_PATH, StatxFlags::BTIME)
            .ok()
            .filter(|s| s.stx_mask & StatxFlags::BTIME.bits() != 0 && s.stx_btime.tv_sec >= 0)
            .map_or(0, |s| {
                s.stx_btime.tv_sec as u64 * 1000 + u64::from(s.stx_btime.tv_nsec) / 1_000_000
            })
    };
    let modified = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|v| v.as_nanos().to_string())
        .ok_or("unsafePath")?;
    let (identity, allocation);
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::*;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let mut standard = FILE_STANDARD_INFO::default();
        // SAFETY: live handle and correct fixed-size output buffers. No links or directories.
        unsafe {
            if GetFileInformationByHandle(f.as_raw_handle().cast(), &mut info) == 0
                || GetFileInformationByHandleEx(
                    f.as_raw_handle().cast(),
                    FileStandardInfo,
                    (&mut standard as *mut FILE_STANDARD_INFO).cast(),
                    size_of_val(&standard) as u32,
                ) == 0
                || info.nNumberOfLinks != 1
                || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || standard.DeletePending
                || standard.Directory
                || standard.AllocationSize < 0
            {
                return Err("unsafePath".into());
            }
        }
        identity = format!(
            "{}-{}-{}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
        );
        allocation = standard.AllocationSize as u64;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err("unsafePath".into());
        }
        identity = format!("{}-{}", m.dev(), m.ino());
        allocation = m.blocks().saturating_mul(512);
    }
    Ok(Stamp {
        identity,
        allocation,
        length: m.len(),
        modified,
        created,
        protected: m.permissions().readonly() || is_protected(path),
    })
}

pub fn inspect(path: &Path) -> DyResult<Stamp> {
    safe_path(path)?;
    inspect_handle(&open(path, false)?, path)
}

/// Open for reading without following a replacement link. Validate the actual
/// handle against the observed file before reading the first byte.
pub(super) fn checked_reader(path: &Path, expected: &Stamp) -> Option<File> {
    safe_path(path).ok()?;
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?
    };
    #[cfg(unix)]
    let file = open(path, false).ok()?;
    if inspect_handle(&file, path).ok()? != *expected {
        return None;
    }
    Some(file)
}

/// A package manifest can describe membership only. Read it from the same
/// revalidated handle with a byte ceiling, without opening any listed paths.
pub(super) fn checked_text(path: &Path, expected: &Stamp, max: u64) -> Option<String> {
    use std::io::Read;
    if expected.length > max {
        return None;
    }
    let file = checked_reader(path, expected)?;
    let mut contents = String::new();
    (&file).take(max + 1).read_to_string(&mut contents).ok()?;
    (contents.len() as u64 == expected.length && inspect_handle(&file, path).ok()? == *expected)
        .then_some(contents)
}

pub fn held_path(path: &Path, id: i64, stamp: &Stamp) -> DyResult<PathBuf> {
    use sha2::{Digest, Sha256};
    let parent = path.parent().ok_or("unsafePath")?;
    let hash = Sha256::digest(format!("{}-{}-{id}", path.display(), stamp.identity).as_bytes());
    Ok(parent.join(format!(
        ".deskyield-hold-{id}-{:x}.dy",
        u64::from_le_bytes(hash[..8].try_into().unwrap())
    )))
}

/// Changing a file, reusing its path, or introducing any link invalidates a receipt.
/// On Windows the checked handle is also the one renamed or disposed of.
pub fn change(source: &Path, target: Option<&Path>, expected: &Stamp) -> DyResult<()> {
    if expected.protected {
        return Err("protected".into());
    }
    safe_path(source)?;
    let f = open(source, true)?;
    let actual = inspect_handle(&f, source)?;
    if actual != *expected {
        return Err("changedArtifact".into());
    }
    if let Some(to) = target {
        safe_path(to)?;
        if source.parent() != to.parent() || fs::symlink_metadata(to).is_ok() {
            return Err("destinationExists".into());
        }
    } else if !source
        .file_name()
        .is_some_and(|s| s.to_string_lossy().starts_with(".deskyield-hold-"))
    {
        return Err("unsafePath".into());
    }
    #[cfg(windows)]
    {
        use std::{
            mem::{offset_of, size_of},
            os::windows::{ffi::OsStrExt, io::AsRawHandle},
        };
        use windows_sys::Win32::Storage::FileSystem::*;
        // SAFETY: allocate the variable-size FILE_RENAME_INFO in aligned, zeroed
        // storage. No overwrite, no parent handle, and no unvalidated redirect.
        let ok = unsafe {
            if let Some(to) = target {
                let units: Vec<u16> = to.as_os_str().encode_wide().collect();
                let bytes = size_of::<FILE_RENAME_INFO>() + units.len() * 2;
                let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
                let ptr = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
                (*ptr).FileNameLength = (units.len() * 2) as u32;
                std::ptr::copy_nonoverlapping(
                    units.as_ptr(),
                    ptr.cast::<u8>()
                        .add(offset_of!(FILE_RENAME_INFO, FileName))
                        .cast(),
                    units.len(),
                );
                SetFileInformationByHandle(
                    f.as_raw_handle().cast(),
                    FileRenameInfo,
                    ptr.cast(),
                    bytes as u32,
                )
            } else {
                let info = FILE_DISPOSITION_INFO { DeleteFile: true };
                SetFileInformationByHandle(
                    f.as_raw_handle().cast(),
                    FileDispositionInfo,
                    (&info as *const FILE_DISPOSITION_INFO).cast(),
                    size_of_val(&info) as u32,
                )
            }
        };
        if ok == 0 {
            return Err(format!("fileInUse|{}", std::io::Error::last_os_error()));
        }
    }
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| "unsafePath");
        if inspect(source)? != actual {
            return Err("changedArtifact".into());
        }
        let src = c(source)?;
        if let Some(to) = target {
            let dst = c(to)?;
            // SAFETY: absolute adjacent path names, both CStrings outlive the system call.
            #[cfg(target_os = "linux")]
            // Some musl versions have no renameat2 libc symbol. Use the same
            // kernel primitive and keep the no-replace guarantee.
            let code = unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    libc::AT_FDCWD,
                    src.as_ptr(),
                    libc::AT_FDCWD,
                    dst.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            };
            #[cfg(target_os = "macos")]
            let code = unsafe { libc::renamex_np(src.as_ptr(), dst.as_ptr(), libc::RENAME_EXCL) };
            if code != 0 {
                return Err(format!("fileInUse|{}", std::io::Error::last_os_error()));
            }
        } else {
            fs::remove_file(source).map_err(|e| format!("fileInUse|{e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuse_link_then_restore_and_purge_exact_file() {
        let d = tempfile::tempdir().unwrap();
        let original = d.path().join("fixture-文件.bin");
        let linked = d.path().join("second");
        fs::write(&original, [22u8; 4097]).unwrap();
        let stamp = inspect(&original).unwrap();
        let held = held_path(&original, 4, &stamp).unwrap();
        fs::hard_link(&original, &linked).unwrap();
        assert!(change(&original, Some(&held), &stamp).is_err());
        fs::remove_file(linked).unwrap();
        change(&original, Some(&held), &stamp).unwrap();
        assert!(!original.exists() && held.is_file());
        fs::write(&original, b"new user file").unwrap();
        assert!(change(&held, Some(&original), &stamp).is_err());
        fs::remove_file(&original).unwrap();
        change(&held, Some(&original), &stamp).unwrap();
        assert_eq!(fs::read(&original).unwrap(), [22u8; 4097]);
        assert!(change(&original, None, &stamp).is_err());
        change(&original, Some(&held), &stamp).unwrap();
        change(&held, None, &stamp).unwrap();
        assert!(!held.exists());
    }
    #[test]
    fn edited_or_replaced_files_do_not_qualify() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("asset");
        fs::write(&file, "ai").unwrap();
        let stamp = inspect(&file).unwrap();
        let hold = held_path(&file, 1, &stamp).unwrap();
        fs::write(&file, "user-edited").unwrap();
        assert!(change(&file, Some(&hold), &stamp).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "user-edited");
        assert!(inspect(d.path()).is_err());
    }
}
