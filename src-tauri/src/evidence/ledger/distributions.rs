//! Describe Python distributions using an already verified RECORD file.
//! Paths in the manifest are compared as strings to this page of receipts.
//! They are never opened, added to the ledger or passed to cleanup.
use super::{Item, guard, representation};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const MAX_FILE: u64 = 256 * 1024;
const PAGE_BYTES: u64 = 1024 * 1024;
const MAX_ROWS: usize = 4096;

fn paths(text: &str) -> Option<HashSet<&str>> {
    let mut members = HashSet::new();
    for row in text.lines() {
        let mut parts = row.rsplitn(3, ',');
        let size = parts.next()?;
        let digest = parts.next()?;
        let name = parts.next()?;
        // Omit coverage if the file uses unsupported CSV quoting, absolute
        // paths, parent escapes, duplicate rows or implausible fields.
        if members.len() >= MAX_ROWS
            || name.len() > 2048
            || name.contains(['"', ',', ':', '\\'])
            || name.chars().any(char::is_control)
            || name.split('/').any(|s| matches!(s, "" | "." | ".."))
            || (!size.is_empty() && size.parse::<u64>().is_err())
            || (!digest.is_empty() && !digest.contains('='))
            || !members.insert(name)
        {
            return None;
        }
    }
    (!members.is_empty()).then_some(members)
}

fn related(a: &Item, b: &Item) -> bool {
    let x = &a.proof;
    let y = &b.proof;
    x.origin == y.origin
        && x.agent == y.agent
        && x.project == y.project
        && x.lineage == y.lineage
        && x.pid == y.pid
        && x.root_pid == y.root_pid
        && x.context.execution_project == y.context.execution_project
        && x.context.session_id == y.context.session_id
        && !x.context.conflict
        && !y.context.conflict
        && (!x.lineage.is_empty() || x.context.session_verified && y.context.session_verified)
}

pub(super) fn display(rows: &[(i64, Item)]) -> Vec<Value> {
    let mut remaining = PAGE_BYTES;
    let mut hints: HashMap<i64, Option<(i64, usize, &str)>> = HashMap::new();
    for (id, record) in rows {
        if record.kind != "package"
            || record.stamp.length > remaining
            || record.stamp.length > MAX_FILE
        {
            continue;
        }
        let path = Path::new(&record.proof.path);
        if path.file_name().and_then(|s| s.to_str()) != Some("RECORD") {
            continue;
        }
        let Some(dir) = path.parent() else { continue };
        let Some(folder) = dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| s.ends_with(".dist-info"))
        else {
            continue;
        };
        let Some(root) = dir
            .parent()
            .filter(|p| p.file_name().is_some_and(|s| s == "site-packages"))
        else {
            continue;
        };
        remaining -= record.stamp.length;
        let Some(text) = guard::checked_text(Path::new(&record.location), &record.stamp, MAX_FILE)
        else {
            continue;
        };
        let Some(names) = paths(&text) else { continue };
        if !names.contains(format!("{folder}/RECORD").as_str()) {
            continue;
        }
        for (other_id, other) in rows {
            if other.kind != "package" || !related(record, other) {
                continue;
            }
            let Ok(relative) = Path::new(&other.proof.path).strip_prefix(root) else {
                continue;
            };
            if names.contains(relative.to_string_lossy().replace('\\', "/").as_str()) {
                // Overlapping manifests give no unique package grouping.
                hints
                    .entry(*other_id)
                    .and_modify(|h| *h = None)
                    .or_insert(Some((*id, names.len(), record.title.as_str())));
            }
        }
    }
    rows.iter()
        .map(|(id, item)| {
            let mut out = representation(*id, item);
            if let Some(Some((record, count, title))) = hints.get(id) {
                out["manifest"] = json!({"id":record,"members":count});
                out["title"] = json!(title);
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_ambiguous_or_out_of_tree_records() {
        assert_eq!(
            paths("a.py,,123\r\npkg.dist-info/RECORD,,\r\n")
                .unwrap()
                .len(),
            2
        );
        for text in [
            "../other,,1",
            "/absolute,,1",
            "C:/outside,,1",
            r"foo\bar,,1",
            "bad,,x",
            "a,,1\na,,1",
            "\"name,1\",,1",
            "a.exe",
        ] {
            assert!(paths(text).is_none(), "{text}");
        }
    }
}
