//! Domain and management contracts shared by transports and persistence.
pub mod api;
pub mod driver;
pub mod intake;
pub mod management;
pub mod persistence;
pub mod tree;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Invalid,
    NotFound,
    Conflict,
    PreconditionRequired,
    PreconditionFailed,
    Forbidden,
    Unauthorized,
    Unavailable,
    Incompatible,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
#[error("{message}")]
pub struct Fault {
    pub kind: ErrorKind,
    pub message: String,
}
impl Fault {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::new(ErrorKind::Invalid, msg)
    }
    pub fn missing(msg: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, msg)
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new(ErrorKind::Conflict, msg)
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unavailable, msg)
    }
    pub fn internal(msg: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, msg)
    }
}
pub type Result<T> = std::result::Result<T, Fault>;
pub fn id() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub agents: Vec<Agent>,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub workspace: WorkspacePolicy,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permissions {
    #[default]
    Default,
    ReadOnly,
}
/// Where the member of a Work runs. An existing directory stays under the
/// user's ownership. A managed directory is provisioned and reclaimed by the daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    Existing,
    Managed,
}
impl WorkspaceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Existing => "existing",
            Self::Managed => "managed",
        }
    }
}
/// Project policy for Work workspaces. Managed checkouts need an explicit root.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePolicy {
    #[serde(default)]
    pub default_mode: Option<WorkspaceMode>,
    #[serde(default)]
    pub managed_root: Option<PathBuf>,
    #[serde(default)]
    pub retention_seconds: u64,
}
/// The Work binding that authorizes a session's working directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceGrant {
    pub work_id: String,
    pub mode: WorkspaceMode,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub executable: PathBuf,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_refs: BTreeMap<String, String>,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub build_fingerprint: String,
    #[serde(default)]
    pub auth_method: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub profile_id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub tags: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Launch {
    pub project: String,
    pub agent: String,
    pub directory: PathBuf,
    pub profile: Profile,
    pub revision: i64,
    /// Present when a Work bound the directory. A session opened directly uses the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceGrant>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Control {
    pub connection_id: String,
    pub control_rev: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub instance: String,
    pub epoch: String,
    pub session: String,
    pub seq: i64,
}
#[derive(Clone, Debug)]
pub enum Position {
    Start,
    Sequence(i64),
    Cursor(Cursor),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub seq: i64,
    pub session_id: String,
    pub kind: String,
    pub source: String,
    pub delivery_mode: String,
    pub received_at: i64,
    pub body: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventPage {
    pub events: Vec<Event>,
    pub next_cursor: Cursor,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub actor: String,
    pub credential_id: Option<String>,
}
impl Identity {
    pub fn owner() -> Self {
        Self {
            actor: "local_owner".into(),
            credential_id: None,
        }
    }
}
pub fn validate_key(key: &str) -> Result<()> {
    if !(1..=255).contains(&key.chars().count()) {
        return Err(Fault::invalid(
            "requestKey must contain 1 to 255 characters",
        ));
    }
    Ok(())
}
