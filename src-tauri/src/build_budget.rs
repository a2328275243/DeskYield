//! Opt-in, client-scoped build parallelism. No shell hooks, command rewriting,
//! global environment changes, authentication or permission settings.
//! Conflicting environment maps are never merged automatically.
use crate::{evidence::guard, model::DyResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const KEYS: [&str; 4] = [
    "CARGO_BUILD_JOBS",
    "CMAKE_BUILD_PARALLEL_LEVEL",
    "CTEST_PARALLEL_LEVEL",
    "RAYON_NUM_THREADS",
];
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Client {
    Codex,
    Claude,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub path: String,
    pub revision: String,
    pub snippet: String,
    pub current: Option<u8>,
    pub conflict: bool,
    pub proposed: u8,
}

fn destination(client: Client) -> DyResult<PathBuf> {
    let (var, folder, name) = match client {
        Client::Codex => ("CODEX_HOME", ".codex", "config.toml"),
        Client::Claude => ("CLAUDE_CONFIG_DIR", ".claude", "settings.json"),
    };
    let dir = std::env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| PathBuf::from(p).join(folder))
        })
        .ok_or("clientMissing")?;
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("clientMissing".into());
    }
    Ok(dir.join(name))
}

fn env(jobs: u8) -> serde_json::Value {
    let values: serde_json::Map<String, serde_json::Value> = KEYS
        .iter()
        .map(|&name| (name.into(), serde_json::Value::String(jobs.to_string())))
        .collect();
    serde_json::Value::Object(values)
}
fn block(jobs: u8) -> String {
    let mut t = String::from("\n# DeskYield build limits v1\n[shell_environment_policy.set]\n");
    for var in KEYS {
        t.push_str(&format!("{var} = \"{jobs}\"\n"))
    }
    t.push_str("# End DeskYield build limits\n");
    t
}
fn claude_prefix(jobs: u8, comma: bool) -> String {
    // The marker is a data-only env variable. It lets us undo our own
    // insertion without reserializing a single pre-existing byte.
    let mut values = env(jobs);
    values["DESKYIELD_BUILD_PROFILE"] = serde_json::Value::String("v1".into());
    format!("\n  \"env\": {values}{}\n", if comma { "," } else { "" })
}
fn unpatch(client: Client, text: &str) -> DyResult<(String, Option<u8>, bool)> {
    match client {
        Client::Codex => {
            let data = toml::from_str::<toml::Value>(text).map_err(|_| "configInvalid")?;
            for jobs in 1..=16 {
                let block = block(jobs);
                if let Some(raw) = text.strip_suffix(&block) {
                    let prior = toml::from_str::<toml::Value>(raw).map_err(|_| "configInvalid")?;
                    if prior
                        .get("shell_environment_policy")
                        .and_then(|p| p.get("set"))
                        .is_some()
                    {
                        return Err("configConflict".into());
                    }
                    return Ok((raw.into(), Some(jobs), false));
                }
            }
            let conflict = data
                .get("shell_environment_policy")
                .and_then(|v| v.get("set"))
                .is_some();
            Ok((text.into(), None, conflict))
        }
        Client::Claude => {
            let data: serde_json::Value =
                serde_json::from_str(text).map_err(|_| "configInvalid")?;
            let root = data.as_object().ok_or("configInvalid")?;
            let at = text.find('{').ok_or("configInvalid")? + 1;
            let (head, body) = text.split_at(at);
            for jobs in 1..=16 {
                for comma in [true, false] {
                    if let Some(tail) = body.strip_prefix(&claude_prefix(jobs, comma)) {
                        let raw = format!("{head}{tail}");
                        let old: serde_json::Value =
                            serde_json::from_str(&raw).map_err(|_| "configInvalid")?;
                        if old.get("env").is_some() {
                            return Err("configConflict".into());
                        }
                        return Ok((raw, Some(jobs), false));
                    }
                }
            }
            Ok((text.into(), None, root.contains_key("env")))
        }
    }
}

fn plan(client: Client, path: &Path, jobs: u8) -> DyResult<(Preview, String)> {
    if !(1..=16).contains(&jobs) {
        return Err("invalidBudget".into());
    }
    if !path.is_file() {
        return Err("clientMissing".into());
    }
    let meta = guard::inspect(path)?;
    if meta.length > 2 * 1024 * 1024
        || fs::metadata(path)
            .map_err(|_| "configInvalid")?
            .permissions()
            .readonly()
    {
        return Err("configInvalid".into());
    }
    let text = fs::read_to_string(path).map_err(|_| "configInvalid")?;
    let (raw, current, mut conflict) = unpatch(client, &text)?;
    let revision = Sha256::digest(text.as_bytes())
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect();
    let snippet = match client {
        Client::Codex => block(jobs),
        Client::Claude => format!("{{{}}}", claude_prefix(jobs, false)),
    };
    let updated = if current == Some(jobs) {
        raw
    } else {
        match client {
            Client::Codex => format!("{raw}{}", block(jobs)),
            Client::Claude => {
                let at = raw.find('{').ok_or("configInvalid")? + 1;
                let comma = !raw[at..].trim_start().starts_with('}');
                format!("{}{}{}", &raw[..at], claude_prefix(jobs, comma), &raw[at..])
            }
        }
    };
    if !conflict {
        let expected = if current == Some(jobs) {
            None
        } else {
            Some(jobs)
        };
        if !unpatch(client, &updated)
            .is_ok_and(|(_, active, collision)| active == expected && !collision)
        {
            conflict = true
        }
    }
    Ok((
        Preview {
            path: path.to_string_lossy().into_owned(),
            revision,
            snippet,
            current,
            conflict,
            proposed: jobs,
        },
        updated,
    ))
}

fn write(client: Client, path: &Path, jobs: u8, revision: &str) -> DyResult<Preview> {
    let (preview, text) = plan(client, path, jobs)?;
    if preview.conflict {
        return Err("configConflict".into());
    }
    if revision != preview.revision {
        return Err("configChanged".into());
    }
    let folder = path.parent().ok_or("configInvalid")?;
    let mut new = tempfile::Builder::new()
        .prefix(".deskyield-edit-")
        .tempfile_in(folder)
        .map_err(|_| "configWrite")?;
    new.write_all(text.as_bytes()).map_err(|_| "configWrite")?;
    new.as_file().sync_all().map_err(|_| "configWrite")?;
    if plan(client, path, jobs)?.0.revision != revision {
        return Err("configChanged".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
        let dst: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let temp = new.into_temp_path();
        let src: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: fixed client names, same-directory temporary, no backup
        // of secrets. Refuse to discard an existing file's security descriptor.
        if unsafe {
            ReplaceFileW(
                dst.as_ptr(),
                src.as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err("configWrite".into());
        }
    }
    #[cfg(not(windows))]
    {
        let original = fs::metadata(path).map_err(|_| "configWrite")?;
        new.as_file()
            .set_permissions(original.permissions())
            .map_err(|_| "configWrite")?;
        new.persist(path).map_err(|_| "configWrite")?;
    }
    Ok(plan(client, path, jobs)?.0)
}

pub fn preview(client: Client, jobs: u8) -> DyResult<Preview> {
    plan(client, &destination(client)?, jobs).map(|(p, _)| p)
}
pub fn apply(client: Client, jobs: u8, revision: &str) -> DyResult<Preview> {
    write(client, &destination(client)?, jobs, revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_preserves_unrelated_bytes_and_refuses_races() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings");
        for (client, raw) in [
            (Client::Claude, "{\r\n  \"theme\": \"dark\"\r\n}\r\n"),
            (Client::Claude, "{}"),
            (
                Client::Codex,
                "# retain comments\nname = \"测试\"\n[shell_environment_policy]\ninherit = \"core\"\n",
            ),
        ] {
            fs::write(&path, raw).unwrap();
            let first = plan(client, &path, 2).unwrap().0;
            assert!(!first.conflict);
            let added = write(client, &path, 2, &first.revision).unwrap();
            assert_eq!(added.current, Some(2));
            assert!(write(client, &path, 2, &first.revision).is_err());
            let updated = write(client, &path, 4, &added.revision).unwrap();
            assert_eq!(updated.current, Some(4));
            let reverted = write(client, &path, 4, &updated.revision).unwrap();
            assert_eq!(reverted.current, None);
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
    }
    #[test]
    fn leave_custom_environment_intact() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("settings");
        for (c, s) in [
            (Client::Claude, r#"{"env":{"CUSTOM":"keep"}}"#),
            (
                Client::Codex,
                "[shell_environment_policy.set]\nCUSTOM = \"keep\"\n",
            ),
        ] {
            fs::write(&file, s).unwrap();
            let result = plan(c, &file, 2).unwrap().0;
            assert!(result.conflict);
            assert!(write(c, &file, 2, &result.revision).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), s);
        }
    }
}
