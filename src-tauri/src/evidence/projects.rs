//! Bind a proven creation to the conversation that initiated it. This module
//! intentionally never reads the artifact path to determine its project.
use super::{
    Proof,
    sessions::{self, Attribution},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Basis {
    Session,
    Unknown,
}

fn workspace(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.to_string_lossy().starts_with("\\\\") {
        return None;
    }
    let mut folder = path;
    for ancestor in path.ancestors() {
        let component = ancestor
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            component.as_str(),
            "node_modules" | ".venv" | "site-packages" | "vendor" | "target" | ".next"
        ) {
            folder = ancestor.parent()?;
        }
    }
    for p in folder.ancestors().take(16) {
        if p.parent().is_none() {
            break;
        }
        if [
            ".git",
            "Cargo.toml",
            "pyproject.toml",
            "go.mod",
            "package.json",
            "pom.xml",
            "CMakeLists.txt",
            "build.gradle",
            "deno.json",
            ".hg",
        ]
        .iter()
        .any(|m| p.join(m).exists())
        {
            return Some(p.to_path_buf());
        }
    }
    None
}

// Windows working-directory queries usually include a trailing separator.
// Keep drive roots intact and never canonicalize against a changing filesystem.
#[cfg(windows)]
fn directory_label(dir: &str) -> String {
    Path::new(dir)
        .components()
        .collect::<PathBuf>()
        .display()
        .to_string()
}

#[derive(Default)]
struct Context {
    dir: Option<String>,
    ids: BTreeSet<String>,
    workspace_keys: BTreeSet<String>,
}

#[derive(Default)]
pub struct Projects {
    identities: HashMap<(u32, u64), Context>,
    checked: HashMap<(u32, u64), Instant>,
    sessions: HashMap<(String, String), Option<Attribution>>,
    misses: HashMap<(String, String), Instant>,
    roots: HashMap<String, (Instant, Option<String>)>,
}

impl Projects {
    /// Thousands of package files can share one working directory. Avoid a
    /// marker walk per file. Never use this cache for session or deletion rights.
    fn execution_project(&mut self, dir: &str) -> Option<String> {
        if let Some((at, root)) = self.roots.get(dir)
            && at.elapsed() < Duration::from_secs(5)
        {
            return root.clone();
        }
        if self.roots.len() >= 512 {
            self.roots.clear()
        }
        let root = workspace(Path::new(dir)).map(|p| p.to_string_lossy().into_owned());
        self.roots
            .insert(dir.into(), (Instant::now(), root.clone()));
        root
    }
    fn observe(&mut self, id: (u32, u64), agent: &str) {
        if self.identities.len() > 8192 {
            self.identities.clear();
            self.checked.clear();
        }
        if self.identities.contains_key(&id)
            && self
                .checked
                .get(&id)
                .is_none_or(|t| t.elapsed() < Duration::from_secs(4))
        {
            return;
        }
        // Long-lived command hosts may change directory. Recheck only on
        // a real event and never clear a known session conflict on refresh.
        let cached = self.identities.entry(id).or_default();
        if let Some(current) = context(id, agent) {
            cached.dir = current.dir;
            if cached.ids.len() < 2 {
                cached.ids.extend(current.ids);
            }
            if cached.workspace_keys.len() < 2 {
                cached.workspace_keys.extend(current.workspace_keys);
            }
        }
        self.checked.insert(id, Instant::now());
    }
    #[cfg(windows)]
    pub fn remember(&mut self, identities: Vec<((u32, u64), &'static str)>) {
        for (id, agent) in identities {
            if !self.identities.contains_key(&id) {
                self.observe(id, agent);
            }
        }
    }
    pub fn bind(&mut self, p: &mut Proof) -> Basis {
        let mut ids = BTreeSet::new();
        let mut workspace_keys = BTreeSet::new();
        let mut execution = None;
        // Do not use the shared app server's default workspace or environment.
        for &id in p.lineage.iter().rev() {
            if Some(id.0) == p.root_pid {
                continue;
            }
            self.observe(id, &p.agent);
            if let Some(ctx) = self.identities.get(&id) {
                if execution.is_none() {
                    execution = ctx.dir.clone()
                }
                ids.extend(ctx.ids.iter().cloned());
                workspace_keys.extend(ctx.workspace_keys.iter().cloned());
            }
        }
        let mut ctx = Attribution::default();
        if ids.len() == 1
            && let Some(id) = ids.pop_first()
        {
            let key = (p.agent.clone(), id.clone());
            if self.sessions.len() > 1024 {
                self.sessions.clear();
                self.misses.clear();
            }
            if self
                .misses
                .get(&key)
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(10))
            {
                self.sessions.remove(&key);
                self.misses.remove(&key);
            }
            let meta = self
                .sessions
                .entry(key.clone())
                .or_insert_with(|| sessions::resolve(&p.agent, &id))
                .clone();
            if meta.is_none() {
                self.misses.entry(key).or_insert_with(Instant::now);
            }
            ctx = meta.unwrap_or_default();
            if workspace_keys.len() > 1
                || workspace_keys
                    .first()
                    .is_some_and(|k| ctx.session_verified && ctx.workspace_key.as_ref() != Some(k))
            {
                ctx = Attribution {
                    conflict: true,
                    ..Default::default()
                };
            }
            ctx.session_id = Some(id);
        } else if ids.len() > 1 {
            ctx.conflict = true
        }
        ctx.execution_project = execution
            .as_deref()
            .and_then(|dir| self.execution_project(dir));
        ctx.execution_dir = execution;
        let basis = if ctx.session_verified {
            p.project = ctx.workspace.clone();
            Basis::Session
        } else {
            p.project = None;
            Basis::Unknown
        };
        p.context = ctx;
        basis
    }
}

#[cfg(windows)]
fn context((pid, birth): (u32, u64), agent: &str) -> Option<Context> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    // Unelevated only. This PID must be a validated tool child, never a PID
    // requested by a plugin or renderer. Discard the short-lived snapshot here.
    if super::win::process(pid)?.1 != birth {
        return None;
    }
    let mut sys = System::new().ok()?;
    let id = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_cwd(UpdateKind::Always)
            .with_environ(UpdateKind::Always),
    );
    let process = sys.process(id)?;
    if super::win::process(pid)?.1 != birth {
        return None;
    }
    let dir = process
        .cwd()
        .and_then(Path::to_str)
        .filter(|s| !s.starts_with("\\\\") && Path::new(s).is_absolute())
        .map(directory_label);
    let ids = process
        .environ()
        .iter()
        .filter_map(|item| {
            let (k, v) = item.to_str()?.split_once('=')?;
            (sessions::marker(agent, k) && sessions::valid_id(v)).then(|| v.to_owned())
        })
        .collect();
    let mut workspace_keys = BTreeSet::new();
    if agent == "Kimi Code" {
        for item in process.environ() {
            if let Some(key) = item
                .to_str()
                .and_then(|v| v.strip_prefix("KIMI_CODE_WORKSPACE_ID="))
                && !key.is_empty()
                && key.len() <= 256
                && !key.chars().any(char::is_control)
            {
                workspace_keys.insert(key.to_owned());
                if workspace_keys.len() >= 2 {
                    break;
                }
            }
        }
    }
    Some(Context {
        dir,
        ids,
        workspace_keys,
    })
}
#[cfg(not(windows))]
fn context(_: (u32, u64), _: &str) -> Option<Context> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    #[ignore = "local opt-in performance probe for non-elevated tool metadata lookup"]
    fn context_cost_probe() {
        use crate::overhead::Meter;
        let mut meter = Meter::default();
        let mut projects = Projects::default();
        let mut tracker = super::super::trace::ToolTracker::default();
        let start = meter.measure(&[]);
        let mut times = vec![];
        let mut fresh_times = vec![];
        let mut equal = 0;
        let mut stable = 0;
        let mut missing = 0;
        let mut changed = 0;
        let mut transient = 0;
        let mut elapsed = 0.;
        for _ in 0..16 {
            let mut cold = || {
                let then = Instant::now();
                let mut reference = super::super::trace::ToolTracker::default().scan();
                fresh_times.push(then.elapsed().as_secs_f64() * 1000.);
                reference.sort_unstable();
                reference
            };
            // Compare only identities that surround the cached scan. A real
            // CLI worker may start or exit between any two process snapshots.
            let first = cold();
            let t = Instant::now();
            let mut tools = tracker.scan();
            let discover = t.elapsed();
            tools.sort_unstable();
            let found = tools.clone();
            projects.remember(tools);
            times.push(discover.as_secs_f64() * 1000.);
            elapsed += t.elapsed().as_secs_f64() * 1000.;
            let last = cold();
            if first == found && last == found {
                equal += 1;
            }
            for pair in first.iter().filter(|v| last.contains(v)) {
                stable += 1;
                if !found.contains(pair) {
                    missing += 1;
                }
            }
            for pair in &found {
                if first.contains(pair) && last.contains(pair) {
                    continue;
                }
                if first
                    .iter()
                    .chain(&last)
                    .any(|v| v.0 == pair.0 && v.1 != pair.1)
                {
                    changed += 1;
                } else {
                    transient += 1;
                }
            }
        }
        let after = meter.measure(&[]);
        times.sort_by(f64::total_cmp);
        fresh_times.sort_by(f64::total_cmp);
        println!(
            "Bracketed discovery, fresh {:.2} ms, cached {:.2} ms. Identical sets in {equal}/16 rounds. Stable {stable}, missing {missing}, changed labels {changed}, transient {transient}.",
            (fresh_times[15] + fresh_times[16]) / 2.,
            (times[7] + times[8]) / 2.
        );
        println!(
            "Context cache {} unique tools in 16 rounds. Cached total {:.2} ms. Private {:.2} -> {:.2} MiB. CPU {:.3}%",
            projects.identities.len(),
            elapsed,
            start.private_mib,
            after.private_mib,
            after.cpu
        );
        assert_eq!((missing, changed), (0, 0));
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "explicit opt-in test from an active Codex conversation"]
    fn local_session_probe() {
        let pid = std::process::id();
        let birth = super::super::win::process(pid).unwrap().1;
        let c = context((pid, birth), "Codex").unwrap();
        assert_eq!(c.ids.len(), 1);
        let id = std::env::var("CODEX_THREAD_ID").unwrap();
        assert!(c.ids.contains(&id));
        let a = sessions::resolve("Codex", &id).unwrap();
        assert!(a.session_verified && a.workspace.is_some());
        assert!(a.session_id.as_deref() == Some(id.as_str()));
        assert!(c.dir.is_some());
    }
    #[test]
    #[cfg(windows)]
    fn normalize_tool_location_without_resolving_or_losing_the_root() {
        assert_eq!(directory_label(r"C:\work\package\"), r"C:\work\package");
        assert_eq!(directory_label("C:/work/项目/"), r"C:\work\项目");
        assert_eq!(directory_label("D:\\"), "D:\\");
    }
    #[test]
    fn workspace_does_not_follow_destination() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("project-A");
        let b = dir.path().join("project-B");
        let global = dir.path().join("global-tools");
        for d in [&a, &b, &global] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("package.json"), "{}").unwrap();
        }
        let mut state = Projects::default();
        let id = "11111111-1111-7111-8111-111111111111";
        let a = a.to_str().unwrap();
        state.sessions.insert(
            ("Codex".into(), id.into()),
            Some(Attribution::verified(id, a, vec![a.into()])),
        );
        state.identities.insert(
            (8, 11),
            Context {
                dir: Some(b.to_string_lossy().into_owned()),
                ids: BTreeSet::from([id.into()]),
                ..Default::default()
            },
        );
        let mut p = Proof {
            path: global.join("npm.cmd").display().to_string(),
            agent: "Codex".into(),
            at: 12,
            pid: Some(8),
            root_pid: Some(7),
            chain: "codex.exe → node.exe".into(),
            values: vec![],
            project: None,
            origin: super::super::Origin::KernelFile,
            lineage: vec![(7, 10), (8, 11)],
            registry_event: None,
            verified_file: None,
            context: Attribution::default(),
        };
        assert_eq!(state.bind(&mut p), Basis::Session);
        assert_eq!(p.context.session_id.as_deref(), Some(id));
        assert_eq!(p.project.as_deref(), Some(a));
        assert_eq!(p.context.execution_project.as_deref(), b.to_str());
        assert!(p.path.contains("global-tools"));
        state
            .identities
            .get_mut(&(8, 11))
            .unwrap()
            .ids
            .insert("another-session-x".into());
        assert_eq!(state.bind(&mut p), Basis::Unknown);
        assert!(p.context.conflict && p.project.is_none());
        state.identities.get_mut(&(8, 11)).unwrap().ids.clear();
        assert_eq!(state.bind(&mut p), Basis::Unknown);
        assert!(p.project.is_none());
        // An exact session ID cannot override a conflicting Kimi workspace.
        let mut matched = Attribution::verified(id, a, vec![a.into()]);
        matched.workspace_key = Some("wd_local".into());
        p.agent = "Kimi Code".to_owned();
        state
            .sessions
            .insert((p.agent.clone(), id.into()), Some(matched));
        let current = state.identities.get_mut(&(8, 11)).unwrap();
        current.ids.insert(id.into());
        current.workspace_keys.insert("wd_local".into());
        assert_eq!(state.bind(&mut p), Basis::Session);
        assert_eq!(p.project.as_deref(), Some(a));
        state.identities.get_mut(&(8, 11)).unwrap().workspace_keys =
            BTreeSet::from(["wd_other".into()]);
        assert_eq!(state.bind(&mut p), Basis::Unknown);
        assert!(p.context.conflict && p.project.is_none() && !p.context.session_verified);
    }
    #[test]
    fn package_inside_install_tree_belongs_to_outer_project() {
        let d = tempfile::tempdir().unwrap();
        let nested = d.path().join("node_modules/a");
        std::fs::create_dir_all(&nested).unwrap();
        for p in [d.path(), &nested] {
            std::fs::write(p.join("package.json"), "{}").unwrap()
        }
        assert_eq!(workspace(&nested).unwrap(), d.path());
    }
}
