//! Summaries from existing receipts only. These calls never inspect directories
//! for neighboring files and never promote an execution event into a creation.
use super::*;

const WINDOW: usize = 128;

// Only used for a display count. A location never supplies a project or
// relaxes the file-identity checks required for an action.
fn in_workspace(path: &str, root: &str, others: &[String]) -> bool {
    let file = Path::new(path);
    let inside = |base: &str| {
        let base = Path::new(base);
        if !base.is_absolute()
            || base
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            return false;
        }
        #[cfg(windows)]
        {
            let mut parts = file.components();
            base.components().all(|part| {
                parts
                    .next()
                    .is_some_and(|piece| piece.as_os_str().eq_ignore_ascii_case(part.as_os_str()))
            })
        }
        #[cfg(not(windows))]
        file.starts_with(base)
    };
    inside(root) || others.iter().any(|base| inside(base))
}

type ReceiptWindow = (Vec<(i64, Item)>, Option<i64>);
fn window(db: &Store, before: i64) -> DyResult<ReceiptWindow> {
    if before <= 0 {
        return Err("invalidSelection".into());
    }
    let mut query = db
        .conn
        .prepare("SELECT id,record FROM receipts WHERE id<?1 ORDER BY id DESC LIMIT ?2")
        .map_err(fail)?;
    let records = query
        .query_map(params![before, (WINDOW + 1) as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(fail)?;
    let mut out = Vec::new();
    let mut last = before;
    let mut next = None;
    for (n, record) in records.enumerate() {
        if n == WINDOW {
            next = Some(last);
            break;
        }
        let (id, raw) = record.map_err(fail)?;
        last = id;
        let item = decode(&raw)?;
        if supported(&item.proof)
            && !matches!(
                item.proof.origin,
                Origin::KernelValue | Origin::KernelExecution
            )
        {
            out.push((id, item));
        }
    }
    Ok((out, next))
}

impl Audit {
    pub fn accounts(&self, db: &Store, before: i64) -> DyResult<Value> {
        let (records, next) = window(db, before)?;
        let mut rows = Vec::new();
        let scanned = records.len();
        for (_, item) in records {
            if !stable(&item) {
                continue;
            }
            let p = &item.proof;
            let registry = p.origin == Origin::KernelKey;
            let workspace = p
                .project
                .as_deref()
                .filter(|_| p.context.session_verified && !p.context.conflict);
            // Installation outside the conversation workspace is a location
            // distinction, never evidence of another project using the file.
            let outside = if !registry {
                workspace.map(|dir| !in_workspace(&p.path, dir, &p.context.workspace_roots))
            } else {
                None
            };
            rows.push(json!({
                "project":workspace,"agent":p.agent,"session":p.context.session_id,
                "at":p.at,"lastUsed":item.uses.iter().map(|u|u.at).max(),"kind":item.kind,
                "disk":item.stamp.allocation,"bytes":item.stamp.length,"registry":registry,
                "state":item.status,"blocked":item.blocked(),"outside":outside,"shared":item.shared,
                "unresolved":item.needs_review || (registry && p.path.starts_with("REL\\"))
            }));
        }
        Ok(json!({"rows":rows,"nextBefore":next,"scanned":scanned,"revision":self.revision}))
    }
    pub(super) fn track_execution(&mut self, db: &Store, p: &mut Proof) -> DyResult<()> {
        if p.origin != Origin::KernelExecution || self.count == 0 || !supported(p) {
            return Ok(());
        }
        let found = db
            .conn
            .query_row(
                "SELECT id,record FROM receipts WHERE path_key=?1",
                [key_of(p)],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(fail)?;
        let Some((id, data)) = found else {
            return Ok(());
        };
        let mut prior = decode(&data)?;
        if !supported(&prior.proof)
            || prior.proof.origin == Origin::KernelKey
            || !stable(&prior)
            || prior.status == Status::Held
        {
            return Ok(());
        }
        self.resolver.bind(p);
        if prior.record_use(p, "execution") {
            db.conn
                .execute(
                    "UPDATE receipts SET record=?1 WHERE id=?2",
                    params![encode(&prior)?, id],
                )
                .map_err(fail)?;
            self.revision += 1;
        }
        Ok(())
    }
    pub fn find_moves(&mut self, db: &Store, before: i64) -> DyResult<Value> {
        if !cfg!(windows) {
            return Err("unsupported".into());
        }
        let (records, next) = window(db, before)?;
        let scanned = records.len();
        let mut moved = 0;
        let mut unresolved = 0;
        for (id, mut item) in records {
            if item.status == Status::Held
                || item.proof.origin == Origin::KernelKey
                || stable(&item)
            {
                continue;
            }
            let Some(target) = guard::relocated(Path::new(&item.location), &item.stamp) else {
                unresolved += 1;
                continue;
            };
            let Some(new) = target.to_str() else {
                unresolved += 1;
                continue;
            };
            let old = item.location.clone();
            item.proof.path = new.to_owned();
            item.location = new.to_owned();
            let new_key = key_of(&item.proof);
            let collision: bool = db
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM receipts WHERE path_key=?1 AND id<>?2)",
                    params![new_key, id],
                    |r| r.get(0),
                )
                .map_err(fail)?;
            if collision || !stable(&item) {
                unresolved += 1;
                continue;
            }
            item.moved_from.get_or_insert(old);
            item.needs_review = true;
            (item.kind, item.title) = component(&item.proof);
            let tx = db.conn.unchecked_transaction().map_err(fail)?;
            // A stale confirmation for the old path must not work at the new
            // path. Allocate a fresh immutable receipt ID after the move.
            let pending: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM moving WHERE id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(fail)?;
            if pending {
                unresolved += 1;
                continue;
            }
            tx.execute("DELETE FROM receipts WHERE id=?1", [id])
                .map_err(fail)?;
            tx.execute(
                "INSERT INTO receipts(path_key,record) VALUES(?1,?2)",
                params![new_key, encode(&item)?],
            )
            .map_err(fail)?;
            tx.commit().map_err(fail)?;
            self.revision += 1;
            moved += 1;
        }
        Ok(json!({"moved":moved,"scanned":scanned,"unresolved":unresolved,"nextBefore":next}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bill_counts_all_session_roots_without_path_prefix_guesses() {
        let base = if cfg!(windows) { "D:/dev/" } else { "/dev/" };
        let file = format!("{base}ui/src/index.ts");
        assert!(in_workspace(&file, &format!("{base}ui/"), &[]));
        assert!(!in_workspace(&file, &format!("{base}u"), &[]));
        assert!(!in_workspace(
            &file,
            &format!("{base}api"),
            &["".to_owned()]
        ));
        assert!(in_workspace(
            &file,
            &format!("{base}api"),
            &[format!("{base}ui/")]
        ));
        assert_eq!(
            in_workspace(&file, &format!("{base}UI"), &[]),
            cfg!(windows)
        );
    }
}
