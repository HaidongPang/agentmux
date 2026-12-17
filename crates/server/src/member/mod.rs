//! Local ACP member tools. Each grant is bound to one live session and Work.
use crate::{
    application::Application,
    contract::{Action, Operation, RELEASE, WorkRef},
    management::ManagementApi,
};
use agentmux_core::driver::StdioServer;
use agentmux_core::persistence::MemberGrant;
use agentmux_core::{ErrorKind, Fault, Result};
use async_trait::async_trait;
use rand::RngCore;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::management::MEMBER_TOKEN_ENV;

#[derive(Clone)]
pub struct MemberTools {
    exe: PathBuf,
    socket: PathBuf,
    grants: Arc<Mutex<HashMap<String, MemberGrant>>>,
}
impl MemberTools {
    pub fn new(socket: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            exe: std::env::current_exe()?.canonicalize()?,
            socket: std::path::absolute(socket)?,
            grants: Default::default(),
        })
    }

    pub(crate) fn server(&self, grant: MemberGrant) -> Result<StdioServer> {
        let exe = self
            .exe
            .to_str()
            .ok_or_else(|| Fault::invalid("AgentMux path must be UTF-8 for ACP"))?;
        let socket = self
            .socket
            .to_str()
            .ok_or_else(|| Fault::invalid("daemon socket path must be UTF-8 for ACP"))?;
        let mut bytes = [0; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let server = StdioServer {
            name: "agentmux-members".into(),
            command: exe.into(),
            args: vec![
                "--socket".into(),
                socket.into(),
                "mcp".into(),
                "--member".into(),
            ],
            env: vec![(MEMBER_TOKEN_ENV.into(), token.clone())],
        };
        self.grants.lock().unwrap().insert(token, grant);
        Ok(server)
    }

    pub(crate) fn get(&self, token: &str) -> Option<MemberGrant> {
        self.grants.lock().unwrap().get(token).cloned()
    }

    pub(crate) fn revoke(&self, connection: &str) {
        self.grants
            .lock()
            .unwrap()
            .retain(|_, grant| grant.connection != connection);
    }
}

#[derive(Clone)]
pub(crate) struct MemberAccess(pub Application, pub MemberGrant);

#[async_trait]
impl ManagementApi for MemberAccess {
    fn permits(&self, operation: Operation) -> bool {
        operation.allowed_member()
    }

    async fn info(&self) -> Result<Value> {
        let context = self.0.store.member_context(self.1.clone()).await?;
        let tools = Operation::ALL
            .iter()
            .filter(|op| {
                op.allowed_member()
                    && (!matches!(op, Operation::UpdateWorkResult | Operation::CloseWork)
                        || context["canPublishResult"] == true)
            })
            .map(|op| op.tool_name())
            .collect::<Vec<_>>();
        Ok(
            json!({"serverVersion":RELEASE,"apiVersion":"v1","tools":tools,"identity":self.1.identity()}),
        )
    }

    async fn execute(&self, action: Action) -> Result<Value> {
        if action.operation().verb() == "GET" {
            return self.dispatch(action).await;
        }
        let access = self.clone();
        tokio::spawn(async move { access.dispatch(action).await })
            .await
            .map_err(|error| Fault::internal(error.to_string()))?
    }
}

impl MemberAccess {
    async fn dispatch(&self, action: Action) -> Result<Value> {
        let app = &self.0;
        let grant = &self.1;
        match action {
            Action::GetWorkMemberContext(_) => app.store.member_context(grant.clone()).await,
            Action::ListTreeNodes(v) => app.store.member_directory(grant.clone(), v.work_id).await,
            Action::GetWork(v) => app.store.member_work(grant.clone(), v.work_id).await,
            Action::ListWorkMessages(v) => {
                app.store
                    .work_messages(v.work_id, v.recipient_id, v.after, Some(grant.clone()))
                    .await
            }
            Action::GetWorkMessage(v) => {
                app.store
                    .work_message(v.work_id, v.message_id, Some(grant.clone()))
                    .await
            }
            Action::CreateWorkMessage(v) => {
                app.send_message(v, grant.identity(), Some(grant.clone()))
                    .await
            }
            Action::UpdateWorkResult(v) => {
                app.publish_result(v, grant.identity(), Some(grant.clone()))
                    .await
            }
            Action::CloseWork(WorkRef { work_id }) => {
                app.close_work(work_id, grant.identity(), Some(grant.clone()))
                    .await
            }
            _ => Err(Fault::new(
                ErrorKind::Forbidden,
                "this operation requires owner access",
            )),
        }
    }
}
