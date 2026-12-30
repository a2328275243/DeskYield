//! Only conversation identifiers belong here. Never persist environment blocks,
//! transcript text, prompts or terminal arguments. An ID is a join key, not proof
//! of creation. The kernel/receipt gate must already have accepted the event.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Attribution {
    pub session_id: Option<String>,
    pub session_verified: bool,
    pub workspace: Option<String>,
    pub workspace_roots: Vec<String>,
    pub execution_dir: Option<String>,
    pub execution_project: Option<String>,
    pub conflict: bool,
}

impl Attribution {
    pub fn verified(id: &str, workspace: &str, roots: Vec<String>) -> Self {
        Self {
            session_id: Some(id.to_owned()),
            session_verified: true,
            workspace: Some(workspace.into()),
            workspace_roots: roots,
            ..Default::default()
        }
    }
}

pub(super) fn valid_id(s: &str) -> bool {
    (16..=96).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn plausible_path(path: &str) -> bool {
    path.len() <= 4096 && !path.chars().any(char::is_control) && Path::new(path).is_absolute()
}

pub(super) fn codex_header(payload: &Value, id: &str) -> Option<Attribution> {
    if !valid_id(id)
        || payload["id"].as_str() != Some(id)
        || payload["session_id"].as_str().is_some_and(|sid| sid != id)
    {
        return None;
    }
    let cwd = payload["cwd"]
        .as_str()
        .filter(|value| plausible_path(value))?;
    let mut roots: Vec<String> = payload["runtime_workspace_roots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| plausible_path(s))
        .take(32)
        .map(str::to_owned)
        .collect();
    if roots.is_empty() {
        roots.push(cwd.to_owned())
    }
    Some(Attribution::verified(id, cwd, roots))
}

fn origin_dir(variable: &str, relative: &str) -> Option<PathBuf> {
    let dir = std::env::var_os(variable).map(PathBuf::from).or_else(|| {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .map(|p| p.join(relative))
    })?;
    (dir.is_absolute() && !dir.to_string_lossy().starts_with("\\\\")).then_some(dir)
}

fn read_codex(base: &Path, id: &str) -> Option<Attribution> {
    let compact = id.replace('-', "");
    let millis = i64::from_str_radix(compact.get(..12)?, 16).ok()?;
    let timestamp = time::OffsetDateTime::from_unix_timestamp(millis / 1000).ok()?;
    let suffix = format!("-{id}.jsonl");
    let mut dirs = Vec::new();
    // Rollout names use local dates, UUIDv7 contains UTC milliseconds.
    for shift in [0, -1, 1] {
        let d = timestamp.checked_add(time::Duration::days(shift))?;
        dirs.push(base.join("sessions").join(format!(
            "{:04}/{:02}/{:02}",
            d.year(),
            u8::from(d.month()),
            d.day()
        )))
    }
    dirs.push(base.join("archived_sessions"));
    let mut found = None;
    for dir in dirs {
        let Ok(files) = dir.read_dir() else { continue };
        for entry in files.flatten() {
            let file = entry.file_name();
            let name = file.to_string_lossy();
            if !name.starts_with("rollout-") || !name.ends_with(&suffix) {
                continue;
            }
            if !entry.file_type().ok()?.is_file() || super::guard::safe_path(&entry.path()).is_err()
            {
                continue;
            }
            let mut first = String::new();
            BufReader::new(File::open(entry.path()).ok()?.take(1024 * 1024))
                .read_line(&mut first)
                .ok()?;
            let record = serde_json::from_str::<Value>(&first).ok()?;
            if record["type"] != "session_meta" {
                return None;
            }
            let matched = codex_header(&record["payload"], id)?;
            if found.is_some() {
                return None;
            }
            found = Some(matched);
        }
    }
    found
}

fn read_claude(base: &Path, id: &str) -> Option<Attribution> {
    let folders = base.join("projects").read_dir().ok()?;
    let mut matched = None;
    for folder in folders.flatten().take(4096) {
        if !folder.file_type().ok()?.is_dir() {
            continue;
        }
        let path = folder.path().join(format!("{id}.jsonl"));
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && !m.is_symlink())
        {
            continue;
        }
        super::guard::safe_path(&path).ok()?;
        let reader = BufReader::new(File::open(path).ok()?.take(1024 * 1024));
        for line in reader.lines().take(32).map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v["sessionId"].as_str() != Some(id) {
                continue;
            }
            if let Some(dir) = v["cwd"].as_str().filter(|v| plausible_path(v)) {
                if matched.is_some() {
                    return None;
                }
                matched = Some(Attribution::verified(id, dir, vec![dir.into()]));
                break;
            }
        }
    }
    matched
}

fn read_opencode(id: &str) -> Option<Attribution> {
    use rusqlite::{Connection, OpenFlags};
    if !id.starts_with("ses_") {
        return None;
    }
    let db_path = origin_dir("XDG_DATA_HOME", ".local/share")?.join("opencode/opencode.db");
    super::guard::safe_path(&db_path).ok()?;
    if !db_path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && !m.is_symlink())
    {
        return None;
    }
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    conn.busy_timeout(std::time::Duration::from_millis(50))
        .ok()?;
    let cwd: String = conn
        .query_row("SELECT directory FROM session WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .ok()?;
    plausible_path(&cwd).then(|| Attribution::verified(id, &cwd, vec![cwd.clone()]))
}

fn read_dsh(base: &Path, id: &str) -> Option<Attribution> {
    if !valid_id(id) {
        return None;
    }
    let mut found = None;
    // Only candidate files under the exact session-ID folder are opened.
    for project in base.join("sessions").read_dir().ok()?.take(4096).flatten() {
        if !project.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let folder = project.path().join(id);
        if !folder
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && !m.is_symlink())
        {
            continue;
        }
        for version in [4, 3] {
            for ext in ["jsonl.zstd", "jsonl"] {
                let file = folder.join(format!("session.v{version}.{ext}"));
                if !file
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && !m.is_symlink())
                {
                    continue;
                }
                super::guard::safe_path(&file).ok()?;
                let limited = File::open(file).ok()?.take(1024 * 1024);
                let stream: Box<dyn Read> = if ext == "jsonl" {
                    Box::new(limited)
                } else {
                    Box::new(
                        ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
                            limited,
                            16 * 1024 * 1024,
                        )
                        .ok()?,
                    )
                };
                let mut line = String::new();
                BufReader::new(stream.take(128 * 1024))
                    .read_line(&mut line)
                    .ok()?;
                let head = serde_json::from_str::<Value>(&line).ok()?;
                if head["type"] != "session" || head["version"] != version || head["id"] != id {
                    return None;
                }
                let dir = head["cwd"].as_str().filter(|s| plausible_path(s))?;
                if found.as_ref().is_some_and(|prev: &String| prev != dir) {
                    return None;
                }
                found = Some(dir.to_owned());
            }
        }
    }
    let dir = found?;
    Some(Attribution::verified(id, &dir, vec![dir.clone()]))
}

fn read_session_record(base: &Path, id: &str, subdir: Option<&str>) -> Option<Attribution> {
    let mut found = None;
    for folder in base.join("projects").read_dir().ok()?.take(4096).flatten() {
        if !folder.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = match subdir {
            Some(part) => folder.path().join(part),
            None => folder.path(),
        };
        let path = dir.join(format!("{id}.jsonl"));
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && !m.is_symlink())
        {
            continue;
        }
        super::guard::safe_path(&path).ok()?;
        let reader = BufReader::new(File::open(path).ok()?.take(256 * 1024));
        for line in reader.lines().take(16).map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v["sessionId"].as_str() != Some(id) {
                continue;
            }
            if let Some(dir) = v["cwd"].as_str().filter(|v| plausible_path(v)) {
                if found.is_some() {
                    return None;
                }
                found = Some(Attribution::verified(id, dir, vec![dir.into()]));
                break;
            }
        }
    }
    found
}

fn read_kimi(base: &Path, id: &str) -> Option<Attribution> {
    let file = base.join("kimi.json");
    if super::guard::inspect(&file).ok()?.length > 1024 * 1024 {
        return None;
    }
    let meta: Value = serde_json::from_reader(BufReader::new(File::open(file).ok()?)).ok()?;
    let mut matching = meta["work_dirs"]
        .as_array()?
        .iter()
        .filter(|v| v["last_session_id"].as_str() == Some(id));
    let row = matching.next()?;
    let path = row["path"].as_str().filter(|v| plausible_path(v))?;
    if matching.next().is_some() {
        return None;
    }
    let present = base
        .join("sessions")
        .read_dir()
        .ok()?
        .take(4096)
        .flatten()
        .any(|entry| entry.file_type().is_ok_and(|f| f.is_dir()) && entry.path().join(id).is_dir());
    present.then(|| Attribution::verified(id, path, vec![path.to_owned()]))
}

pub fn resolve(agent: &str, id: &str) -> Option<Attribution> {
    if !valid_id(id) {
        return None;
    }
    match agent {
        "Codex" => read_codex(&origin_dir("CODEX_HOME", ".codex")?, id),
        "Claude Code" => read_claude(&origin_dir("CLAUDE_CONFIG_DIR", ".claude")?, id),
        "OpenCode" => read_opencode(id),
        "DeepSeek Harness" => read_dsh(&origin_dir("DSH_HOME", ".dsh")?, id),
        "Qwen Code" => read_session_record(&origin_dir("QWEN_HOME", ".qwen")?, id, Some("chats")),
        "Kimi Code" => read_kimi(&origin_dir("KIMI_SHARE_DIR", ".kimi")?, id),
        "CodeBuddy" => {
            read_session_record(&origin_dir("CODEBUDDY_CONFIG_DIR", ".codebuddy")?, id, None)
        }
        "Qoder CLI" => read_session_record(&origin_dir("QODER_HOME", ".qoder")?, id, None),
        _ => None,
    }
}

#[cfg(any(windows, test))]
pub(super) fn marker(agent: &str, name: &str) -> bool {
    matches!(
        (agent, name),
        ("Codex", "CODEX_THREAD_ID" | "CODEX_SESSION_ID")
            | ("Claude Code", "CLAUDE_CODE_SESSION_ID")
            | ("OpenCode", "OPENCODE_SESSION_ID")
            | ("DeepSeek Harness", "DSH_SESSION_ID")
            | ("Qwen Code", "QWEN_CODE_SESSION_ID" | "QWEN_SESSION_ID")
            | ("Kimi Code", "KIMI_SESSION_ID")
            | ("CodeBuddy", "CODEBUDDY_SESSION_ID")
            | ("Qoder CLI", "QODER_SESSION_ID")
            | ("TRAE CLI", "TRAECLI_SESSION_ID" | "TRAE_THREAD_ID")
            | ("iFlow CLI", "IFLOW_SESSION_ID")
            | ("Gemini CLI", "GEMINI_CLI_SESSION_ID" | "GEMINI_SESSION_ID")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dsh_and_qwen_require_exact_match() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "session_test_1_123456";
        let d = tmp.path().join("sessions/any").join(id);
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("session.v4.jsonl");
        let header = serde_json::json!({"type":"session","version":4,"id":id,"cwd":tmp.path()});
        std::fs::write(&file, format!("{header}\n")).unwrap();
        assert!(read_dsh(tmp.path(), id).unwrap().session_verified);
        assert!(!marker("DeepSeek Harness", "DSH_PTY_SESSION_ID"));
        let q = tmp.path().join("projects/one/chats");
        std::fs::create_dir_all(&q).unwrap();
        std::fs::write(
            q.join(format!("{id}.jsonl")),
            serde_json::json!({"sessionId":id,"cwd":tmp.path()}).to_string(),
        )
        .unwrap();
        assert!(read_session_record(tmp.path(), id, Some("chats")).is_some());
        std::fs::write(&file, "{\"type\":\"session\",\"id\":\"other\"}\n").unwrap();
        assert!(read_dsh(tmp.path(), id).is_none());
    }
    #[test]
    #[ignore = "explicit local header-only verification of installed DeepSeek Harness"]
    fn dsh_local_header_probe() {
        let base = origin_dir("DSH_HOME", ".dsh").unwrap();
        let mut versions = std::collections::BTreeSet::new();
        for project in base.join("sessions").read_dir().unwrap().flatten() {
            if let Ok(files) = project.path().read_dir() {
                for entry in files.flatten() {
                    for v in [3, 4] {
                        if versions.contains(&v)
                            || !entry
                                .path()
                                .join(format!("session.v{v}.jsonl.zstd"))
                                .is_file()
                        {
                            continue;
                        }
                        if let Some(id) = entry.file_name().to_str()
                            && let Some(meta) = read_dsh(&base, id)
                        {
                            assert_eq!(meta.session_id.as_deref(), Some(id));
                            assert!(meta.session_verified && meta.workspace.is_some());
                            versions.insert(v);
                        }
                    }
                    if versions.len() == 2 {
                        break;
                    }
                }
            }
        }
        println!(
            "Verified DSH metadata for compressed session versions {versions:?}. IDs and paths withheld."
        );
        assert_eq!(versions.len(), 2);
    }
    #[test]
    fn rejects_id_collisions_and_bad_locations() {
        assert!(!valid_id("../session-1234567890"));
        assert!(!marker("Claude Code", "CODEX_SESSION_ID"));
        assert!(!marker("Codex", "PATH"));
        let dir = tempfile::tempdir().unwrap();
        let meta = serde_json::json!({"id":"aabbccddeeff1122","session_id":"aabbccddeeff1123","cwd":dir.path()});
        assert!(codex_header(&meta, "aabbccddeeff1122").is_none());
    }
    #[test]
    fn exact_session_id_selects_workspace_even_with_other_sessions_same_day() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2023/11/14");
        std::fs::create_dir_all(&day).unwrap();
        for (id, name) in [
            ("018bcfe5-6800-7000-8000-000000000001", "A"),
            ("018bcfe5-6800-7000-8000-000000000002", "B"),
        ] {
            let entry = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":home.path().join(name)}});
            std::fs::write(
                day.join(format!("rollout-2023-11-14-{id}.jsonl")),
                entry.to_string(),
            )
            .unwrap();
        }
        let a = read_codex(home.path(), "018bcfe5-6800-7000-8000-000000000001").unwrap();
        assert!(a.workspace.unwrap().ends_with("A"));
        assert!(read_codex(home.path(), "018bcfe5-6800-7000-8000-000000000003").is_none());
    }
}
