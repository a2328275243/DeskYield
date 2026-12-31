//! Types shared by the desktop IPC, the test bridge and the scheduler.
//! A snapshot deliberately has no field for argv, cwd, environment or window titles.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub type DyResult<T> = Result<T, String>;
pub const MIB: u64 = 1024 * 1024;
pub const SAMPLE_MS: u64 = 2_000;
pub const HISTORY_SECONDS: u64 = 900;

pub fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Auto,
    Work,
    Game,
    Idle,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Budget {
    pub cpu: u8,
    pub memory_mib: u64,
    pub slots: u8,
}

impl Budget {
    fn validate(&self) -> DyResult<()> {
        if !(1..=100).contains(&self.cpu)
            || !(64..=4_194_304).contains(&self.memory_mib)
            || !(1..=32).contains(&self.slots)
        {
            return Err("invalidBudget".into());
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    pub app: String,
    pub mode: Mode,
    pub enabled: bool,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plugin {
    pub version: u8,
    pub id: String,
    pub name: String,
    pub executables: Vec<String>,
    #[serde(default)]
    pub alert_mib: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledPlugin {
    pub manifest: Plugin,
    pub enabled: bool,
}

pub fn normalized_exe(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

fn is_name(name: &str, limit: usize) -> bool {
    !name.trim().is_empty() && name.len() <= limit && !name.chars().any(|c| c.is_control())
}
pub fn valid_exe(exe: &str) -> bool {
    is_name(exe, 200)
        && !matches!(exe, "." | "..")
        && exe == exe.trim()
        && !exe.contains(['/', '\\', '?', ':', '*', '|', '"', '<', '>'])
        && !normalized_exe(exe).is_empty()
}

impl Plugin {
    pub fn validate(&self) -> DyResult<()> {
        if self.version != 1
            || self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-._".contains(&c))
            || !is_name(&self.name, 80)
            || !(1..=20).contains(&self.executables.len())
            || self.executables.iter().any(|e| !valid_exe(e))
            || self
                .alert_mib
                .is_some_and(|x| !(1..=4_194_304).contains(&x))
        {
            return Err("invalidPlugin".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    Zh,
    En,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum QueuePolicy {
    Fifo,
    Fit,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub language: Language,
    pub mode: Mode,
    pub work: Budget,
    pub game: Budget,
    pub idle: Budget,
    pub idle_minutes: u16,
    pub reserve_mib: u64,
    pub policy: QueuePolicy,
    pub alert_cpu: u8,
    pub alert_mib: u64,
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub start_in_tray: bool,
    #[serde(default)]
    pub guardian: bool,
    pub rules: Vec<Rule>,
    pub plugins: Vec<InstalledPlugin>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::Zh,
            mode: Mode::Auto,
            work: Budget {
                cpu: 60,
                memory_mib: 8192,
                slots: 4,
            },
            game: Budget {
                cpu: 15,
                memory_mib: 3072,
                slots: 1,
            },
            idle: Budget {
                cpu: 100,
                memory_mib: 12_288,
                slots: 6,
            },
            reserve_mib: 1024,
            policy: QueuePolicy::Fit,
            idle_minutes: 5,
            alert_cpu: 65,
            alert_mib: 4096,
            minimize_to_tray: true,
            start_in_tray: false,
            guardian: false,
            rules: vec![
                Rule {
                    app: "Game.exe".into(),
                    mode: Mode::Game,
                    enabled: true,
                },
                Rule {
                    app: "Zoom.exe".into(),
                    mode: Mode::Work,
                    enabled: true,
                },
                Rule {
                    app: "ms-teams.exe".into(),
                    mode: Mode::Work,
                    enabled: true,
                },
            ],
            plugins: Vec::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> DyResult<()> {
        self.work.validate()?;
        self.game.validate()?;
        self.idle.validate()?;
        if self.idle_minutes > 1440
            || self.reserve_mib > 4_194_304
            || !(1..=100).contains(&self.alert_cpu)
            || !(1..=4_194_304).contains(&self.alert_mib)
            || self.rules.len() > 128
            || self.plugins.len() > 64
        {
            return Err("invalidSettings".into());
        }
        let mut apps = HashSet::new();
        for rule in &self.rules {
            if rule.mode == Mode::Auto
                || !valid_exe(&rule.app)
                || !apps.insert(normalized_exe(&rule.app))
            {
                return Err("invalidRule".into());
            }
        }
        let mut ids = HashSet::new();
        let mut exes = HashSet::new();
        for p in &self.plugins {
            p.manifest.validate()?;
            if !ids.insert(&p.manifest.id)
                || p.manifest
                    .executables
                    .iter()
                    .any(|e| !exes.insert(normalized_exe(e)))
            {
                return Err("duplicatePlugin".into());
            }
        }
        Ok(())
    }

    pub fn effective(&self, env: &Activity) -> (Mode, &'static str) {
        if self.mode != Mode::Auto {
            return (self.mode, "manual");
        }
        if let Some(app) = &env.foreground {
            let key = normalized_exe(app);
            if let Some(rule) = self
                .rules
                .iter()
                .find(|r| r.enabled && normalized_exe(&r.app) == key)
            {
                return (rule.mode, "app");
            }
        }
        if env.fullscreen {
            return (Mode::Game, "fullscreen");
        }
        if self.idle_minutes > 0
            && env
                .idle_secs
                .is_some_and(|s| s >= u64::from(self.idle_minutes) * 60)
        {
            return (Mode::Idle, "idle");
        }
        (Mode::Work, "default")
    }

    pub fn budget(&self, mode: Mode) -> Budget {
        match mode {
            Mode::Idle => self.idle,
            Mode::Game => self.game,
            _ => self.work,
        }
    }
}

#[derive(Clone, Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub foreground: Option<String>,
    pub idle_secs: Option<u64>,
    pub fullscreen: bool,
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub at: u64,
    pub cpu: f32,
    pub used_mib: u64,
    pub total_mib: u64,
    pub available_mib: u64,
    pub agent_cpu: f32,
    pub agent_mib: u64,
    pub commit_free_mib: Option<u64>,
    pub commit_limit_mib: Option<u64>,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRow {
    pub pid: u32,
    pub parent: Option<u32>,
    pub name: String,
    pub agent: Option<String>,
    pub worker: bool,
    pub started: u64,
    pub elapsed: u64,
    pub cpu: f32,
    pub memory_mib: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_mib: Option<f64>,
    pub ports: Vec<String>,
    pub alerts: Vec<&'static str>,
    pub control: Option<ExternalIdentity>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalIdentity {
    pub birth: String,
    pub limit: Option<u8>,
    pub resident_cap_mib: Option<u64>,
    /// Positive values are enforced hard caps. Zero is a soft working-set
    /// target and None means Windows could not report the current setting.
    pub system_resident_mib: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_recovery: Option<u32>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum ExternalAction {
    Limit { cpu: u8 },
    Resident { mib: u64 },
    ReleaseResident,
    RestoreSoft { change: u32 },
    Release,
    Stop,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    pub os: String,
    pub arch: String,
    pub cores: usize,
    pub platform: String,
    pub tray: bool,
    pub port_status: String,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Selected {
    pub pid: u32,
    pub birth: String,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Snapshot,
    Poll {
        after: u64,
        epoch: u64,
    },
    CompactTray {
        enabled: bool,
    },
    Guardian {
        enabled: bool,
    },
    ReleaseAll,
    EndSelected {
        targets: Vec<Selected>,
    },
    Settings {
        settings: Box<Settings>,
    },
    Mode {
        mode: Mode,
    },
    External {
        pid: u32,
        birth: String,
        operation: ExternalAction,
    },
    StartBenchmark {
        cpu: u8,
    },
    CancelBenchmark,
    ClearHistory,
    Artifacts,
    Accounts {
        before: Option<i64>,
    },
    ProjectFiles {
        project: Option<String>,
        before: Option<i64>,
    },
    FindMoves {
        before: Option<i64>,
    },
    Recovery {
        before: Option<i64>,
    },
    EarlierArtifacts {
        before: i64,
    },
    Capture {
        enabled: bool,
    },
    Decide {
        ids: Vec<i64>,
        action: crate::evidence::Decision,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_precedence() {
        let mut settings = Settings::default();
        let mut activity = Activity {
            foreground: Some("game.EXE".into()),
            idle_secs: Some(300),
            fullscreen: false,
        };
        assert_eq!(settings.effective(&activity), (Mode::Game, "app"));
        activity.foreground = Some("mygame.exe".into());
        assert_eq!(settings.effective(&activity), (Mode::Idle, "idle"));
        activity.fullscreen = true;
        assert_eq!(settings.effective(&activity), (Mode::Game, "fullscreen"));
        settings.mode = Mode::Work;
        assert_eq!(settings.effective(&activity), (Mode::Work, "manual"));
    }
    #[test]
    fn plugin_is_data_only() {
        assert!(
            serde_json::from_str::<Plugin>(
                r#"{"id":"x","name":"X","version":1,"executables":["x.exe"],"script":"run()"}"#
            )
            .is_err()
        );
        assert!(!valid_exe("../x"));
        assert!(!valid_exe("*"));
        assert!(!valid_exe("bad\0name"));
        assert!(Settings::default().validate().is_ok());
    }
    #[test]
    fn duplicate_match_is_rejected() {
        let mut s = Settings::default();
        let mut r = s.rules[0].clone();
        r.app = "game".to_string();
        s.rules.push(r);
        assert_eq!(s.validate().unwrap_err(), "invalidRule");
    }
}
