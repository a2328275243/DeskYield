//! Only inspect keys named by a trusted create receipt. Never enumerate uninstall
//! hives, read value contents or accept a frontend-supplied registry path.
#[cfg(windows)]
use super::ValueStamp;
use super::{Proof, guard::Stamp};
use crate::model::DyResult;

pub fn confirmed_bytes(p: &Proof) -> u64 {
    p.values.iter().map(|v| u64::from(v.bytes)).sum()
}

/// A relative Software path may only acquire the explicitly reported hive.
/// Reject suffix matches under a different parent, even on a reused object.
pub fn compatible_name(original: &str, next: &str) -> bool {
    if original.eq_ignore_ascii_case(next) {
        return true;
    }
    let Some(relative) = original.strip_prefix("REL\\") else {
        return false;
    };
    let explicit = next
        .strip_prefix("HKCU\\")
        .or_else(|| next.strip_prefix("HKLM\\"))
        .or_else(|| {
            next.strip_prefix("HKU\\")
                .and_then(|s| s.split_once('\\'))
                .filter(|(sid, _)| {
                    sid.starts_with("S-1-")
                        && sid.len() > 4
                        && sid[4..].bytes().all(|v| v.is_ascii_digit() || v == b'-')
                })
                .map(|(_, path)| path)
        });
    explicit.is_some_and(|name| relative.eq_ignore_ascii_case(name))
}

pub fn inspect(p: &Proof, location: &str) -> DyResult<Stamp> {
    if location.starts_with("REL\\") {
        return Ok(Stamp {
            identity: "relative".into(),
            length: confirmed_bytes(p),
            allocation: 0,
            modified: String::new(),
            created: p.at,
            protected: true,
        });
    }
    #[cfg(windows)]
    {
        native::inspect(p, location)
    }
    #[cfg(not(windows))]
    {
        Err("protected".into())
    }
}

pub fn held(path: &str, id: i64) -> DyResult<String> {
    let (base, _) = path.rsplit_once('\\').ok_or("unsafePath")?;
    Ok(format!("{base}\\DeskYield-Hold-{id:016x}"))
}

#[cfg(not(windows))]
pub fn change(_: &Proof, _: &str, _: Option<&str>, _: &Stamp) -> DyResult<Stamp> {
    Err("protected".into())
}
#[cfg(windows)]
pub use native::change;

#[cfg(windows)]
mod native {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        io,
        ptr::{null, null_mut},
        sync::OnceLock,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, LocalFree, RtlNtStatusToDosError},
        Security::{Authorization::ConvertSidToStringSidW, *},
        System::{
            Registry::*,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn err(code: u32) -> String {
        if code == 2 || code == 3 {
            return "missingArtifact".into();
        }
        format!("keyAccess|{}", io::Error::from_raw_os_error(code as i32))
    }
    fn my_sid() -> Option<&'static str> {
        static SID: OnceLock<Option<String>> = OnceLock::new();
        SID.get_or_init(|| unsafe {
            let mut token = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut buf = [0usize; 256];
            let mut need = 0;
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                size_of_val(&buf) as u32,
                &mut need,
            );
            CloseHandle(token);
            if ok == 0 {
                return None;
            }
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            let mut s = null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut s) == 0 {
                return None;
            }
            let mut n = 0;
            while *s.add(n) != 0 {
                n += 1;
            }
            let text = String::from_utf16(std::slice::from_raw_parts(s, n)).ok();
            LocalFree(s.cast());
            text
        })
        .as_deref()
    }

    pub fn short_hive(location: &str) -> String {
        if let Some(tail) = location.strip_prefix("HKU\\")
            && let Some((sid, path)) = tail.split_once('\\')
            && my_sid().is_some_and(|s| s.eq_ignore_ascii_case(sid))
        {
            return format!("HKCU\\{path}");
        }
        location.into()
    }

    fn split(location: &str) -> DyResult<(HKEY, &str)> {
        if location.contains('\0')
            || location.len() > 8192
            || location
                .split('\\')
                .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err("unsafePath".into());
        }
        let (hive, rest) = location.split_once('\\').ok_or("unsafePath")?;
        let base = match hive {
            "HKCU" => HKEY_CURRENT_USER,
            "HKLM" => HKEY_LOCAL_MACHINE,
            "HKU" => HKEY_USERS,
            _ => return Err("protected".into()),
        };
        if hive != "HKU" && !rest.to_ascii_lowercase().starts_with("software\\") {
            return Err("protected".into());
        }
        Ok((base, rest))
    }
    fn may_change(location: &str) -> bool {
        let name = location.to_lowercase();
        let Some(rest) = name.strip_prefix("hkcu\\software\\") else {
            return false;
        };
        let guarded = [
            "microsoft",
            "classes",
            "policies",
            "clients",
            "registeredapplications",
            "wow6432node",
            "windows",
            "deskyield",
        ];
        !guarded.contains(&rest.split('\\').next().unwrap_or(""))
            && !rest.split('\\').any(|n| {
                matches!(
                    n,
                    "uninstall"
                        | "run"
                        | "runonce"
                        | "services"
                        | "shell"
                        | "startupapproved"
                        | "policies"
                )
            })
    }
    fn open(location: &str, write: bool) -> DyResult<Key> {
        let (base, rest) = split(location)?;
        let mut h = null_mut();
        let access = KEY_READ | if write { KEY_WRITE | 0x10000 } else { 0 };
        // SAFETY: the exact native view is used. Opening the link itself avoids
        // following a final symbolic key. Link-valued keys are protected below.
        let rc = unsafe {
            RegOpenKeyExW(
                base,
                wide(rest).as_ptr(),
                REG_OPTION_OPEN_LINK,
                access,
                &mut h,
            )
        };
        if rc != 0 {
            return Err(err(rc));
        }
        Ok(Key(h))
    }

    fn snapshot(k: &Key, p: &Proof, location: &str) -> DyResult<Stamp> {
        let mut sub = 0;
        let mut count = 0;
        let mut longest = 0;
        let mut t = FILETIME::default();
        let code = unsafe {
            RegQueryInfoKeyW(
                k.0,
                null_mut(),
                null_mut(),
                null(),
                &mut sub,
                null_mut(),
                null_mut(),
                &mut count,
                &mut longest,
                null_mut(),
                null_mut(),
                &mut t,
            )
        };
        if code != 0 {
            return Err(err(code));
        }
        if count > 4096 || longest > 16383 {
            return Err("protected".into());
        }
        let mut name = vec![0u16; longest as usize + 2];
        let mut current = Vec::new();
        for i in 0..count {
            let mut len = name.len() as u32;
            let (mut kind, mut bytes) = (0, 0);
            // lpData is null. Only names (hashed immediately), type and byte counts are inspected.
            let rc = unsafe {
                RegEnumValueW(
                    k.0,
                    i,
                    name.as_mut_ptr(),
                    &mut len,
                    null(),
                    &mut kind,
                    null_mut(),
                    &mut bytes,
                )
            };
            if rc != 0 {
                return Err(err(rc));
            }
            if kind == REG_LINK {
                return Err("protected".into());
            }
            current.push(super::super::value_stamp(
                &String::from_utf16_lossy(&name[..len as usize]),
                kind,
                bytes,
            ));
        }
        current.sort();
        let mut known: Vec<ValueStamp> = p.values.clone();
        known.sort();
        let last = (u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime);
        let id = Sha256::digest(serde_json::to_vec(&(sub, &current)).unwrap());
        let included = current
            .iter()
            .filter(|v| known.contains(v))
            .map(|v| u64::from(v.bytes))
            .sum();
        Ok(Stamp {
            identity: id.iter().map(|b| format!("{b:02x}")).collect(),
            length: included,
            allocation: 0,
            modified: last.to_string(),
            created: p.at,
            protected: !may_change(location)
                || !may_change(&p.path)
                || sub != 0
                || known != current,
        })
    }

    pub fn inspect(p: &Proof, location: &str) -> DyResult<Stamp> {
        snapshot(&open(location, false)?, p, location)
    }
    fn delete_verified_leaf(key: &Key) -> DyResult<()> {
        use windows_sys::Wdk::System::Registry::NtDeleteKey;
        // SAFETY: an ordinary, local, non-predefined key opened with DELETE.
        // Use the exact handle already checked by snapshot. Looking the path
        // up a second time could delete a different object after a rename.
        let status = unsafe { NtDeleteKey(key.0) };
        if status < 0 {
            return Err(err(unsafe { RtlNtStatusToDosError(status) }));
        }
        Ok(())
    }
    pub fn change(
        p: &Proof,
        source: &str,
        target: Option<&str>,
        expected: &Stamp,
    ) -> DyResult<Stamp> {
        if !may_change(source) || !may_change(&p.path) || expected.protected {
            return Err("protected".into());
        }
        let key = open(source, true)?;
        if snapshot(&key, p, source)? != *expected {
            return Err("changedArtifact".into());
        }
        let (parent, leaf) = source.rsplit_once('\\').ok_or("unsafePath")?;
        if let Some(dest) = target {
            let (new_parent, new_leaf) = dest.rsplit_once('\\').ok_or("unsafePath")?;
            if new_parent != parent
                || !may_change(dest)
                || !(new_leaf.starts_with("DeskYield-Hold-") || dest == p.path)
            {
                return Err("unsafePath".into());
            }
            if !matches!(open(dest,false),Err(e) if e=="missingArtifact") {
                return Err("destinationExists".into());
            }
            // Rename the validated key handle. Windows refuses to overwrite another key.
            let code = unsafe { RegRenameKey(key.0, null(), wide(new_leaf).as_ptr()) };
            if code != 0 {
                return Err(err(code));
            }
            snapshot(&key, p, dest)
        } else {
            if !leaf.starts_with("DeskYield-Hold-") || p.path == source {
                return Err("protected".into());
            }
            delete_verified_leaf(&key)?;
            Ok(expected.clone())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn protected_scopes_are_not_writable() {
            for v in [
                r"HKLM\Software\Example",
                r"HKCU\Software\Classes\abc",
                r"REL\Software\Anything",
                r"HKCU\Software\Microsoft\Example",
                r"HKCU\Software\App\Uninstall\Entry",
            ] {
                assert!(!may_change(v))
            }
            assert!(may_change(r"HKCU\Software\Example\Generated"));
            assert!(my_sid().is_some());
        }
        #[test]
        fn registry_replacement_at_same_name_survives_handle_delete() {
            let name = format!(
                "DeskYieldTest-identity-{}-{}",
                std::process::id(),
                crate::model::now_ms()
            );
            let path = format!("Software\\{name}");
            let moved = format!("{name}-moved");
            let create = || {
                let mut key = null_mut();
                let mut created = 0;
                let rc = unsafe {
                    RegCreateKeyExW(
                        HKEY_CURRENT_USER,
                        wide(&path).as_ptr(),
                        0,
                        null(),
                        REG_OPTION_VOLATILE,
                        KEY_ALL_ACCESS,
                        null(),
                        &mut key,
                        &mut created,
                    )
                };
                assert_eq!((rc, created), (0, REG_CREATED_NEW_KEY));
                Key(key)
            };
            let first = create();
            assert_eq!(
                unsafe { RegRenameKey(first.0, null(), wide(&moved).as_ptr()) },
                0
            );
            let replacement = create();
            delete_verified_leaf(&first).unwrap();
            drop(first);
            assert!(open(&format!(r"HKCU\{path}"), false).is_ok());
            assert!(open(&format!(r"HKCU\Software\{moved}"), false).is_err());
            delete_verified_leaf(&replacement).unwrap();
            drop(replacement);
            assert!(open(&format!(r"HKCU\{path}"), false).is_err());
        }
        #[test]
        fn verified_key_can_be_held_restored_and_removed() {
            let token = format!(
                "DeskYieldTest-unit-{}-{}",
                std::process::id(),
                crate::model::now_ms()
            );
            let path = format!("Software\\{token}");
            let mut h = null_mut();
            let mut created = 0;
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    wide(&path).as_ptr(),
                    0,
                    null(),
                    REG_OPTION_VOLATILE,
                    KEY_ALL_ACCESS,
                    null(),
                    &mut h,
                    &mut created,
                )
            };
            assert_eq!((rc, created), (0, REG_CREATED_NEW_KEY));
            let key = Key(h);
            let value = 17u32;
            assert_eq!(
                unsafe {
                    RegSetValueExW(
                        key.0,
                        wide("Size").as_ptr(),
                        0,
                        REG_DWORD,
                        (&value as *const u32).cast(),
                        4,
                    )
                },
                0
            );
            drop(key);
            let pth = format!("HKCU\\{path}");
            let mut p = super::super::super::Proof {
                origin: super::super::super::Origin::KernelKey,
                path: pth.clone(),
                pid: None,
                root_pid: None,
                chain: String::new(),
                registry_event: None,
                verified_file: None,
                agent: "fixture".into(),
                project: None,
                at: crate::model::now_ms(),
                lineage: vec![],
                values: vec![],
                context: Default::default(),
            };
            assert!(inspect(&p, &pth).unwrap().protected);
            p.values
                .push(super::super::super::value_stamp("Size", REG_DWORD, 4));
            let stamp = inspect(&p, &pth).unwrap();
            assert_eq!(stamp.length, 4);
            let hold = super::super::held(&pth, p.at as i64).unwrap();
            let stamp = change(&p, &pth, Some(&hold), &stamp).unwrap();
            assert!(inspect(&p, &pth).is_err());
            let stamp = change(&p, &hold, Some(&pth), &stamp).unwrap();
            let stamp = change(&p, &pth, Some(&hold), &stamp).unwrap();
            change(&p, &hold, None, &stamp).unwrap();
            assert!(inspect(&p, &hold).is_err());
        }
    }
}
#[cfg(windows)]
pub use native::short_hive;
