use super::{key, read_json};
use crate::contract::*;
use agentmux_core::{WorkspaceMode, tree::TreeSpec};
use anyhow::{Context, Result, anyhow, ensure};
use clap::{Args, Subcommand};
use serde_json::json;
use std::path::PathBuf;

#[derive(Args)]
pub(super) struct CreateWorkArgs {
    #[arg(long)]
    project: String,
    /// Configured agent for a one-member Work.
    #[arg(long, conflicts_with = "spec")]
    agent: Option<String>,
    /// Local JSON TreeSpec for the Work.
    #[arg(long, value_name = "FILE")]
    spec: Option<PathBuf>,
    /// Run in this existing directory. A local daemon resolves a relative path from here.
    #[arg(long, value_name = "DIR", conflicts_with = "managed")]
    cwd: Option<PathBuf>,
    /// Run in an independent checkout that the daemon prepares for this Work.
    #[arg(long)]
    managed: bool,
    /// First input as text.
    #[arg(long, conflicts_with = "content")]
    text: Option<String>,
    /// First input as ordered ACP content blocks.
    #[arg(long, value_name = "JSON")]
    content: Option<String>,
    #[arg(long)]
    request_key: Option<String>,
}
impl CreateWorkArgs {
    /// A local daemon shares this filesystem, so a relative directory is resolved
    /// where the command runs. A remote daemon only takes its own absolute paths.
    pub(super) fn input(self, local: bool) -> Result<CreateWorkInput> {
        let workspace = match (self.managed, self.cwd) {
            (true, _) => Some(WorkspaceSelection {
                mode: WorkspaceMode::Managed,
                path: None,
            }),
            (false, Some(directory)) => {
                let directory = if directory.is_absolute() {
                    directory
                } else {
                    ensure!(
                        local,
                        "--cwd must be an absolute path on the daemon host for a remote daemon"
                    );
                    directory
                        .canonicalize()
                        .with_context(|| format!("resolve --cwd {}", directory.display()))?
                };
                let path = directory
                    .into_os_string()
                    .into_string()
                    .map_err(|_| anyhow!("--cwd must be valid UTF-8"))?;
                Some(WorkspaceSelection {
                    mode: WorkspaceMode::Existing,
                    path: Some(path),
                })
            }
            (false, None) => None,
        };
        let content = match (self.content, self.text) {
            (Some(data), _) => Some(serde_json::from_str(&data)?),
            (None, Some(text)) => Some(vec![json!({"type":"text","text":text})]),
            (None, None) => None,
        };
        Ok(CreateWorkInput {
            project_id: self.project,
            agent_id: self.agent,
            tree: self.spec.map(read_json::<TreeSpec>).transpose()?,
            request_key: key(self.request_key),
            workspace,
            content,
        })
    }
}
#[derive(Subcommand)]
pub(super) enum WorkCommands {
    Create(CreateWorkArgs),
    List {
        #[arg(long)]
        project: String,
        #[arg(long)]
        after: Option<i64>,
    },
    Get {
        work: String,
    },
    /// Publish a conclusion and leave the Work open.
    UpdateResult {
        work: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        if_revision: Option<i64>,
        #[arg(long)]
        request_key: Option<String>,
    },
    Close {
        work: String,
    },
}
#[derive(Subcommand)]
pub(super) enum MessageCommands {
    Create {
        work: String,
        #[arg(long)]
        to: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        request_key: Option<String>,
    },
    List {
        work: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        after: Option<i64>,
    },
    Get {
        work: String,
        message: String,
    },
}
impl WorkCommands {
    pub(super) fn action(self, local: bool) -> Result<Action> {
        Ok(match self {
            Self::Create(args) => Action::CreateWork(args.input(local)?),
            Self::List { project, after } => Action::ListWorks(ProjectPageQuery {
                project_id: project,
                after,
            }),
            Self::Get { work } => Action::GetWork(WorkRef { work_id: work }),
            Self::UpdateResult {
                work,
                text,
                if_revision,
                request_key,
            } => Action::UpdateWorkResult(UpdateWorkResultInput {
                work_id: work,
                result: WorkResultText { text },
                expected_revision: if_revision,
                request_key: key(request_key),
            }),
            Self::Close { work } => Action::CloseWork(WorkRef { work_id: work }),
        })
    }
}

impl MessageCommands {
    pub(super) fn action(self) -> Action {
        match self {
            Self::Create {
                work,
                to,
                text,
                request_key,
            } => Action::CreateWorkMessage(CreateWorkMessageInput {
                work_id: work,
                recipient_id: to,
                text,
                request_key: key(request_key),
            }),
            Self::List { work, to, after } => Action::ListWorkMessages(WorkMessagesQuery {
                work_id: work,
                recipient_id: to,
                after,
            }),
            Self::Get { work, message } => Action::GetWorkMessage(WorkMessageRef {
                work_id: work,
                message_id: message,
            }),
        }
    }
}

#[derive(Subcommand)]
pub(super) enum EntryCommands {
    Create {
        work: String,
        #[arg(long = "to", value_name = "MEMBER")]
        recipients: Vec<String>,
        #[arg(long, conflicts_with = "content", required_unless_present = "content")]
        text: Option<String>,
        #[arg(long, value_name = "JSON")]
        content: Option<String>,
        #[arg(long)]
        request_key: Option<String>,
    },
    Get {
        work: String,
        entry: String,
    },
    List {
        work: String,
        #[arg(long)]
        after: Option<i64>,
    },
}
impl EntryCommands {
    pub(super) fn action(self) -> Result<Action> {
        Ok(match self {
            Self::Create {
                work,
                recipients,
                text,
                content,
                request_key,
            } => Action::CreateWorkEntry(CreateWorkEntryInput {
                work_id: work,
                request_key: key(request_key),
                recipients: (!recipients.is_empty()).then_some(recipients),
                content: match (text, content) {
                    (Some(text), _) => vec![json!({"type":"text","text":text})],
                    (None, Some(content)) => serde_json::from_str(&content)?,
                    _ => anyhow::bail!("entry requires input"),
                },
            }),
            Self::Get { work, entry } => Action::GetWorkEntry(WorkEntryRef {
                work_id: work,
                entry_id: entry,
            }),
            Self::List { work, after } => Action::ListWorkEntries(WorkEntriesQuery {
                work_id: work,
                after,
            }),
        })
    }
}
