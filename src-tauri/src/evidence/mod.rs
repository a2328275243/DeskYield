//! Creation evidence is a separate trust domain from the task manager.
//! No PID, filename, folder, plugin or timestamp heuristic is an artifact receipt.
use serde::{Deserialize, Serialize};
pub(crate) mod guard;
pub(crate) mod keys;
mod ledger;
mod service;
pub use service::Service;
mod projects;
mod receipts;
pub mod sessions;
pub use ledger::{Audit, Decision};

#[cfg(windows)]
pub(crate) mod trace;
#[cfg(windows)]
pub mod win;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    KernelFile,
    KernelExecution,
    KernelKey,
    KernelValue,
    CodexPatch,
    ClaudeWrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Ord, PartialOrd)]
pub struct ValueStamp {
    pub tag: String,
    pub kind: u32,
    pub bytes: u32,
}

#[cfg(windows)]
pub(super) fn value_stamp(name: &str, kind: u32, bytes: u32) -> ValueStamp {
    use sha2::{Digest, Sha256};
    ValueStamp {
        tag: Sha256::digest(name.to_lowercase().as_bytes())
            .iter()
            .map(|n| format!("{n:02x}"))
            .collect(),
        kind,
        bytes,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proof {
    pub origin: Origin,
    pub at: u64,
    pub agent: String,
    pub root_pid: Option<u32>,
    pub pid: Option<u32>,
    pub chain: String,
    pub path: String,
    pub project: Option<String>,
    /// Collector-local sequence, never the native registry object address.
    /// A later value update can only complete the same pending creation.
    #[serde(default, alias = "label", skip_serializing_if = "Option::is_none")]
    pub registry_event: Option<u64>,
    /// Only the local importer can set this. A delayed insert must match the
    /// file whose contents were checked during parsing. Never accept it over IPC.
    #[serde(skip)]
    pub(crate) verified_file: Option<guard::Stamp>,
    #[serde(default)]
    pub context: sessions::Attribution,
    /// PID plus creation FILETIME. Never associate a later process by PID alone.
    #[serde(default)]
    pub lineage: Vec<(u32, u64)>,
    #[serde(default)]
    pub values: Vec<ValueStamp>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum Wire {
    Ready {
        files: bool,
        registry: bool,
    },
    Proof {
        item: Box<Proof>,
    },
    Heartbeat {
        dropped: u64,
        registry_stats: [u64; 4],
        usage: Option<Overhead>,
    },
    Stopped {
        dropped: u64,
        registry_stats: [u64; 4],
    },
    #[cfg(debug_assertions)]
    Diagnostic {
        message: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LiveInfo {
    pub status: String,
    pub files: bool,
    pub registry: bool,
    pub dropped: u64,
    pub registry_stats: [u64; 4],
    pub usage: Option<Overhead>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overhead {
    pub private_mib: f64,
    pub cpu: f64,
    pub instances: u16,
    pub incomplete: bool,
}

#[cfg(windows)]
pub fn maybe_worker() -> bool {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|v| v == "--dy-capture") {
        return false;
    }
    if let Some(key) = args.next().and_then(|k| k.into_string().ok())
        && args.next().is_none()
        && let Err(e) = win::collect(&key)
    {
        eprintln!("DeskYield event capture: {e}");
    }
    true
}

#[cfg(not(windows))]
pub fn maybe_worker() -> bool {
    false
}
