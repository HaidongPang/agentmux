use super::read_json;
use crate::contract::*;
use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(super) enum EventCommands {
    Create {
        #[arg(long)]
        project: String,
        #[arg(long)]
        file: PathBuf,
    },
    Get {
        #[arg(long)]
        project: String,
        event: String,
    },
    List {
        #[arg(long)]
        project: String,
        #[arg(long)]
        after: Option<i64>,
    },
}
impl EventCommands {
    pub(super) fn action(self) -> Result<Action> {
        Ok(match self {
            Self::Create { project, file } => Action::CreateProjectEvent(CreateProjectEventInput {
                project_id: project,
                event: read_json(file)?,
            }),
            Self::Get { project, event } => Action::GetProjectEvent(ProjectEventRef {
                project_id: project,
                event_id: event,
            }),
            Self::List { project, after } => Action::ListProjectEvents(ProjectPageQuery {
                project_id: project,
                after,
            }),
        })
    }
}
