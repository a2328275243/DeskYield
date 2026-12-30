//! Optional portable receipt import. Only parse a file explicitly selected by
//! the user. Prompts, terminal output, requested commands and proposed patches
//! do not become records. Require success plus exact file contents and birth.
use super::{Origin, Proof, guard};
use crate::model::DyResult;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn at(v: &Value) -> Option<u64> {
    let n = OffsetDateTime::parse(v["timestamp"].as_str()?, &Rfc3339)
        .ok()?
        .unix_timestamp_nanos();
    (n / 1_000_000).try_into().ok()
}
fn canonical_text(s: &str) -> String {
    s.replace("\r\n", "\n")
}
fn verified(root: &Path, path: &str, content: &str, when: u64, origin: Origin) -> Option<Proof> {
    if content.is_empty() || content.len() > 4 * 1024 * 1024 {
        return None;
    }
    let file = root.join(path);
    if !file.is_absolute() || !root.is_absolute() {
        return None;
    }
    let info = guard::inspect(&file).ok()?;
    if info.length > 4 * 1024 * 1024 || info.created == 0 || info.created.abs_diff(when) > 30_000 {
        return None;
    }
    let text = guard::checked_text(&file, &info, 4 * 1024 * 1024)?;
    if canonical_text(&text) != canonical_text(content) {
        return None;
    }
    if guard::inspect(&file).ok()? != info {
        return None;
    }
    let (agent, chain) = match origin {
        Origin::CodexPatch => ("Codex", "Codex → patch_apply_end · add"),
        Origin::ClaudeWrite => ("Claude Code", "Claude Code → Write · create"),
        _ => return None,
    };
    Some(Proof {
        origin,
        at: when,
        agent: agent.into(),
        root_pid: None,
        pid: None,
        chain: chain.into(),
        path: file.to_str()?.into(),
        project: Some(root.to_str()?.into()),
        registry_event: None,
        verified_file: Some(info),
        lineage: vec![],
        values: vec![],
        context: Default::default(),
    })
}

/// The selected session must be in the native product's local storage. A random
/// JSONL dropped in a project is not a trusted file list.
fn store_for(path: &Path) -> Option<Origin> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)?;
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    let file = path.file_name()?.to_str()?;
    if !file.ends_with(".jsonl") {
        return None;
    }
    if file.starts_with("rollout-")
        && (path.starts_with(codex.join("sessions"))
            || path.starts_with(codex.join("archived_sessions")))
    {
        return Some(Origin::CodexPatch);
    }
    if path.starts_with(claude.join("projects")) {
        return Some(Origin::ClaudeWrite);
    }
    None
}

pub(super) fn read(path: &Path) -> DyResult<Vec<Proof>> {
    let info = guard::inspect(path)?;
    let origin = store_for(path).ok_or("sessionLocation")?;
    if info.length > 128 * 1024 * 1024 {
        return Err("sessionLarge".into());
    }
    let f = guard::checked_reader(path, &info).ok_or("sessionLocation")?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("sessionLocation")?;
    parse(BufReader::new(f.take(info.length)), origin, name)
}

const MAX_LINE: u64 = 6 * 1024 * 1024;
const MAX_PROOFS: usize = 4096;

fn append(out: &mut Vec<Proof>, item: Proof, remaining: &mut usize) -> DyResult<()> {
    let strings = item.path.len()
        + item.project.as_ref().map_or(0, String::len)
        + item.context.workspace.as_ref().map_or(0, String::len)
        + item
            .context
            .workspace_roots
            .iter()
            .map(String::len)
            .sum::<usize>();
    if out.len() >= MAX_PROOFS || strings > *remaining {
        return Err("sessionLarge".into());
    }
    *remaining -= strings;
    out.push(item);
    Ok(())
}

fn parse(mut reader: impl BufRead, origin: Origin, filename: &str) -> DyResult<Vec<Proof>> {
    let mut root = None;
    let mut attribution = super::sessions::Attribution::default();
    let mut out = Vec::new();
    let mut writes = HashMap::new();
    let mut bytes = 0usize;
    let mut remaining = 16 * 1024 * 1024;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| "invalidSession")?;
        if n == 0 {
            break;
        }
        bytes += n;
        let skip = n as u64 > MAX_LINE;
        if skip && line.last() != Some(&b'\n') {
            bytes += reader.skip_until(b'\n').map_err(|_| "invalidSession")?;
        }
        if bytes > 128 * 1024 * 1024 {
            return Err("sessionLarge".into());
        }
        if skip {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let payload = &v["payload"];
        let data_type = v["type"].as_str().unwrap_or("");
        if origin == Origin::CodexPatch {
            if data_type == "session_meta" {
                let Some(id) = payload["id"].as_str().filter(|s| {
                    super::sessions::valid_id(s) && filename.ends_with(&format!("-{s}.jsonl"))
                }) else {
                    return Err("invalidSession".into());
                };
                if id.contains(['\\', '/']) || root.is_some() {
                    return Err("invalidSession".into());
                }
                root = payload["cwd"].as_str().map(PathBuf::from);
                attribution = super::sessions::codex_header(payload, id).ok_or("invalidSession")?;
            }
            if data_type != "event_msg"
                || payload["type"] != "patch_apply_end"
                || payload["success"] != true
            {
                continue;
            }
            if let (Some(folder), Some(time), Some(changes)) =
                (&root, at(&v), payload["changes"].as_object())
            {
                for (name, item) in changes {
                    if item["type"] == "add"
                        && let Some(text) = item["content"].as_str()
                        && let Some(mut record) = verified(folder, name, text, time, origin)
                    {
                        record.context = attribution.clone();
                        append(&mut out, record, &mut remaining)?;
                    }
                }
            }
        } else if origin == Origin::ClaudeWrite {
            let Some(session) = v["sessionId"].as_str() else {
                continue;
            };
            if !super::sessions::valid_id(session) || filename != format!("{session}.jsonl") {
                continue;
            }
            if data_type == "assistant"
                && let Some(calls) = v["message"]["content"].as_array()
            {
                for item in calls {
                    if item["type"] == "tool_use"
                        && item["name"] == "Write"
                        && let (Some(id), Some(path), Some(text)) = (
                            item["id"].as_str(),
                            item["input"]["file_path"].as_str(),
                            item["input"]["content"].as_str(),
                        )
                    {
                        if writes.len() >= 256 {
                            return Err("sessionLarge".into());
                        }
                        if id.is_empty()
                            || id.len() > 256
                            || path.len() > 8192
                            || text.len() > 4 * 1024 * 1024
                        {
                            continue;
                        }
                        // A pending tool call needs only a digest, not another
                        // copy of each potentially multi-megabyte file body.
                        let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
                        if writes
                            .insert(id.to_owned(), (path.to_owned(), hash))
                            .is_some()
                        {
                            return Err("invalidSession".into());
                        }
                    }
                }
            }
            if data_type == "user"
                && v["toolUseResult"]["type"] == "create"
                && let (Some(results), Some(dir), Some(time)) = (
                    v["message"]["content"].as_array(),
                    v["cwd"].as_str(),
                    at(&v),
                )
            {
                for item in results {
                    if item["type"] == "tool_result"
                        && item["is_error"] == false
                        && let Some(id) = item["tool_use_id"].as_str()
                        && let Some((name, hash)) = writes.remove(id)
                        && v["toolUseResult"]["filePath"] == name
                        && let Some(text) = v["toolUseResult"]["content"].as_str()
                        && Sha256::digest(text.as_bytes())[..] == hash
                        && let Some(mut record) =
                            verified(Path::new(dir), &name, text, time, origin)
                    {
                        record.context = super::sessions::Attribution::verified(
                            session,
                            dir,
                            vec![dir.to_owned()],
                        );
                        append(&mut out, record, &mut remaining)?;
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn claude_needs_matching_created_content_and_identity() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("new.txt");
        std::fs::write(&file, "hello").unwrap();
        let sid = "11111111-1111-7111-8111-111111111111";
        let call = json!({"type":"assistant","sessionId":sid,"message":{"content":[{"type":"tool_use","id":"write-1","name":"Write","input":{"content":"hello","file_path":file}}]}});
        let mut result = json!({"type":"user","sessionId":sid,"timestamp":OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),"cwd":folder.path(),
            "toolUseResult":{"type":"create","filePath":file,"content":"hello"},
            "message":{"content":[{"type":"tool_result","tool_use_id":"write-1","is_error":false}]}});
        let run = |v: &Value| {
            parse(
                format!("{call}\n{v}\n").as_bytes(),
                Origin::ClaudeWrite,
                &format!("{sid}.jsonl"),
            )
            .unwrap()
        };
        let valid = run(&result);
        assert_eq!(valid.len(), 1);
        assert!(valid[0].verified_file.is_some());
        assert_eq!(valid[0].context.session_id.as_deref(), Some(sid));
        result["toolUseResult"]["type"] = json!("update");
        assert!(run(&result).is_empty());
        result["toolUseResult"]["type"] = json!("create");
        result["toolUseResult"]["content"] = json!("different");
        assert!(run(&result).is_empty());
        result["toolUseResult"]["content"] = json!("hello");
        result["message"]["content"][0]["tool_use_id"] = json!("another");
        assert!(run(&result).is_empty());
    }
    #[test]
    fn skip_oversized_lines_and_require_complete_session_id() {
        let folder = tempfile::tempdir().unwrap();
        let start =
            json!({"type":"session_meta","payload":{"id":"1111111111111111","cwd":folder.path()}});
        let mut bytes = vec![b'x'; MAX_LINE as usize + 7];
        bytes.extend_from_slice(format!("\n{start}\n").as_bytes());
        assert!(
            parse(
                &bytes[..],
                Origin::CodexPatch,
                "rollout-1111111111111111.jsonl"
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            parse(
                &bytes[..],
                Origin::CodexPatch,
                "rollout-0991111111111111111.jsonl"
            )
            .is_err()
        );
    }
    #[test]
    fn accept_completed_add_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "built").unwrap();
        let file = "rollout-1111111111111111.jsonl";
        let start =
            json!({"type":"session_meta","payload":{"id":"1111111111111111","cwd":dir.path()}});
        let mut event = json!({"type":"event_msg","timestamp":OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),
            "payload":{"type":"patch_apply_end","success":true,"changes":{"a.txt":{"type":"add","content":"built"}}}});
        let run = |evt: &Value| {
            parse(
                format!("{start}\n{evt}").as_bytes(),
                Origin::CodexPatch,
                file,
            )
            .unwrap()
            .len()
        };
        assert_eq!(run(&event), 1);
        event["payload"]["success"] = json!(false);
        assert_eq!(run(&event), 0);
        event["payload"]["success"] = json!(true);
        std::fs::write(dir.path().join("a.txt"), "edited").unwrap();
        assert_eq!(run(&event), 0);
        event["payload"]["changes"]["a.txt"] = json!({"type":"update","content":"edited"});
        assert_eq!(run(&event), 0);
    }
}
