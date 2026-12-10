use super::{ProjectFilterArgs, key, render};
use crate::{
    contract::*,
    management::{ManagementApi, StreamEvent},
};
use agentmux_core::{ErrorKind, Fault};
use anyhow::{Context, Result};
use clap::Subcommand;
use futures_util::StreamExt;
use std::time::Duration;

#[derive(Subcommand)]
pub(super) enum Session {
    Create {
        #[arg(long)]
        project: String,
        #[arg(long)]
        agent: String,
        #[arg(long)]
        request_key: Option<String>,
    },
    List(ProjectFilterArgs),
    Get {
        session: String,
    },
    Resume {
        session: String,
        #[arg(long)]
        full_history: bool,
    },
    ListEvents {
        session: String,
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        limit: Option<u16>,
    },
    Watch {
        session: String,
    },
    Cancel {
        session: String,
    },
    Close {
        session: String,
    },
}
impl Session {
    pub(super) async fn run(self, remote: &dyn ManagementApi, json_mode: bool) -> Result<()> {
        let action = match self {
            Session::Create {
                project,
                agent,
                request_key,
            } => Action::CreateSession(CreateSessionInput {
                project_id: project,
                agent_id: agent,
                request_key: key(request_key),
            }),
            Session::List(v) => Action::ListSessions(ProjectFilter {
                project_id: v.project,
            }),
            Session::Get { session } => Action::GetSession(SessionRef {
                session_id: session,
            }),
            Session::Resume {
                session,
                full_history,
            } => Action::ResumeSession(ResumeSessionInput {
                session_id: session,
                full_history,
            }),
            Session::ListEvents {
                session,
                after,
                limit,
            } => Action::ListSessionEvents(SessionEventsQuery {
                session_id: session,
                after: after.map(|v| serde_json::from_str(&v)).transpose()?,
                limit,
            }),
            Session::Watch { session } => {
                return tokio::select! {r=watch(remote,&session,json_mode)=>r,_=tokio::signal::ctrl_c()=>Ok(())};
            }
            Session::Cancel { ref session } | Session::Close { ref session } => {
                let snapshot = remote
                    .execute(Action::GetSession(SessionRef {
                        session_id: session.clone(),
                    }))
                    .await?;
                let target = SessionControlInput {
                    session_id: session.clone(),
                    connection_id: snapshot["connectionId"]
                        .as_str()
                        .context("session is disconnected")?
                        .into(),
                    control_rev: snapshot["controlRev"]
                        .as_i64()
                        .context("missing control revision")?,
                };
                if matches!(self, Session::Cancel { .. }) {
                    Action::CancelSession(target)
                } else {
                    Action::CloseSession(target)
                }
            }
        };
        render(&remote.execute(action).await?, json_mode);
        Ok(())
    }
}

async fn watch(remote: &dyn ManagementApi, session: &str, json_mode: bool) -> Result<()> {
    let mut cursor = None;
    loop {
        if cursor.is_none() {
            let snapshot = remote
                .execute(Action::GetSession(SessionRef {
                    session_id: session.into(),
                }))
                .await?;
            cursor = Some(serde_json::from_value(snapshot["cursor"].clone())?);
            render(&snapshot, json_mode);
        }
        let mut stream = match remote
            .follow_events(SessionEventsQuery {
                session_id: session.into(),
                after: cursor.clone().map(SessionEventOffset::Cursor),
                limit: None,
            })
            .await
        {
            Ok(r) => r,
            Err(Fault {
                kind: ErrorKind::Conflict,
                ..
            }) => {
                cursor = None;
                continue;
            }
            Err(Fault {
                kind: ErrorKind::Unavailable,
                ..
            }) => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        while let Some(update) = stream.next().await {
            match update? {
                StreamEvent::Committed {
                    event,
                    cursor: next,
                } if event.kind != "view_replaced" => {
                    render(&serde_json::to_value(event)?, json_mode);
                    cursor = Some(next);
                }
                _ => {
                    cursor = None;
                    break;
                }
            }
        }
        if cursor.is_some() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}
