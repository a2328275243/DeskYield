//! Kimi Code v2 catalog and session index. Session messages, agent logs and
//! state contents are deliberately outside this lookup.
use super::{Attribution, plausible_path, valid_id};
use crate::evidence::guard;
use serde_json::Value;
use std::path::Path;

fn metadata(path: &Path, limit: u64) -> Option<String> {
    let stamp = guard::inspect(path).ok()?;
    guard::checked_text(path, &stamp, limit)
}

pub(super) fn resolve(base: &Path, id: &str) -> Option<Attribution> {
    if !valid_id(id) || !base.is_absolute() {
        return None;
    }
    let index = metadata(&base.join("session_index.jsonl"), 8 * 1024 * 1024)?;
    let mut matched: Option<(String, String)> = None;
    for line in index.lines().filter(|s| s.contains(id)) {
        if line.len() > 16384 {
            return None;
        }
        let row: Value = serde_json::from_str(line).ok()?;
        if row["sessionId"].as_str() != Some(id) {
            continue;
        }
        let dir = Path::new(row["sessionDir"].as_str()?);
        let relative = dir.strip_prefix(base.join("sessions")).ok()?;
        let mut nodes = relative.components();
        let bucket = nodes.next()?.as_os_str().to_str()?;
        if bucket.is_empty()
            || bucket.len() > 256
            || matches!(bucket, "." | "..")
            || nodes.next()?.as_os_str() != id
            || nodes.next().is_some()
        {
            return None;
        }
        let work = row["workDir"].as_str().filter(|s| plausible_path(s))?;
        let root = match row.get("projectRoot") {
            None => work,
            Some(entry) => entry.as_str().filter(|s| plausible_path(s))?,
        };
        if let Some((previous, previous_root)) = &matched {
            if previous != bucket || Path::new(previous_root) != Path::new(root) {
                return None;
            }
        } else {
            matched = Some((bucket.to_owned(), root.to_owned()));
        }
    }
    let (bucket, root) = matched?;
    // Consult only a fixed path below the configured home. An index cannot
    // point the application at arbitrary paths for existence checks.
    guard::inspect(
        &base
            .join("sessions")
            .join(&bucket)
            .join(id)
            .join("state.json"),
    )
    .ok()?;
    let projects: Value =
        serde_json::from_str(&metadata(&base.join("projects.json"), 2 * 1024 * 1024)?).ok()?;
    if !matches!(projects["schema_version"].as_u64(), Some(1 | 2))
        || projects["deleted_project_ids"]
            .as_array()
            .is_some_and(|v| v.iter().any(|p| p.as_str() == Some(&bucket)))
    {
        return None;
    }
    let entry = projects["projects"].get(&bucket)?;
    let canonical = entry["root"].as_str().filter(|s| plausible_path(s))?;
    if Path::new(canonical) != Path::new(&root) {
        return None;
    }
    let mut roots = vec![canonical.to_owned()];
    if let Some(extra) = entry["additional_dirs"].as_array() {
        roots.extend(
            extra
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| plausible_path(s))
                .take(31)
                .map(str::to_owned),
        );
    }
    let mut result = Attribution::verified(id, canonical, roots);
    result.workspace_key = Some(bucket);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    #[test]
    fn catalog_index_and_local_session_must_agree() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let ws = base.join("workspace");
        let dir = ws.join("subproject");
        let bucket = "wd_workspace_example";
        let id = "ses_aa11223344556677";
        let session = base.join("sessions").join(bucket).join(id);
        fs::create_dir_all(&session).unwrap();
        let index = base.join("session_index.jsonl");
        let catalog = base.join("projects.json");
        let record = json!({"sessionId":id,"sessionDir":session,"workDir":dir,"projectRoot":ws});
        let mut projects =
            json!({"schema_version":2,"projects":{(bucket):{"root":ws,"additional_dirs":[dir]}}});
        fs::write(&catalog, projects.to_string()).unwrap();
        fs::write(&index, format!("{record}\n")).unwrap();
        assert!(resolve(base, id).is_none());
        fs::write(session.join("state.json"), "opaque").unwrap();
        let matched = resolve(base, id).unwrap();
        assert_eq!(matched.workspace.as_deref(), ws.to_str());
        assert_eq!(matched.workspace_key.as_deref(), Some(bucket));
        assert_eq!(matched.workspace_roots.len(), 2);
        assert!(resolve(base, "ses_aa11223344556678").is_none());
        let mut conflict = record.clone();
        conflict["projectRoot"] = json!(dir);
        fs::write(&index, format!("{record}\n{conflict}\n")).unwrap();
        assert!(resolve(base, id).is_none());
        fs::write(&index, format!("{record}\n")).unwrap();
        projects["deleted_project_ids"] = json!([bucket]);
        fs::write(&catalog, projects.to_string()).unwrap();
        assert!(resolve(base, id).is_none());
        projects["deleted_project_ids"] = json!([]);
        projects["projects"][bucket]["root"] = json!(dir);
        fs::write(&catalog, projects.to_string()).unwrap();
        assert!(resolve(base, id).is_none());
    }
    #[test]
    #[ignore = "optional offline Kimi 2 catalog check using a synthetic session"]
    fn installed_kimi_index() {
        let base = std::path::PathBuf::from(std::env::var_os("KIMI_CODE_HOME").unwrap());
        let id = std::env::var("DY_TEST_KIMI_SESSION").unwrap();
        let path = std::env::var("DY_TEST_PROJECT").unwrap();
        let result = resolve(&base, &id).unwrap();
        assert_eq!(result.session_id.as_ref(), Some(&id));
        assert!(result.session_verified && result.workspace_key.is_some());
        assert!(
            result
                .workspace
                .is_some_and(|p| Path::new(&p) == Path::new(&path))
        );
    }
}
