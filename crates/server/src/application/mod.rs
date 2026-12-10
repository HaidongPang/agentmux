use crate::{
    contract::*,
    intake::Subscription,
    management::{self, DeviceOperation, Endpoint, EventStream, ManagementApi},
    member::MemberTools,
    session::Backends,
};
use agentmux_core::persistence::{StateStore, TreeView};
use agentmux_core::{Control, ErrorKind, Fault, Identity, Result, driver::AgentConnector};
use async_trait::async_trait;
use rand::RngCore;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct Application {
    pub(crate) store: StateStore,
    pub(crate) backends: Backends,
    pub(crate) subscriptions: Arc<Vec<Subscription>>,
    pub(crate) event_wakeup: Arc<tokio::sync::Notify>,
    /// Works whose managed workspace is being inspected or reclaimed right now.
    pub(crate) reclaiming: Arc<Mutex<HashSet<String>>>,
}
impl Application {
    pub fn new(
        store: StateStore,
        connector: Arc<dyn AgentConnector>,
        resolve_secret: fn(&str) -> Result<String>,
        member_tools: Option<MemberTools>,
    ) -> Self {
        Self {
            backends: Backends::new(store.clone(), connector, resolve_secret, member_tools),
            subscriptions: Default::default(),
            event_wakeup: Default::default(),
            store,
            reclaiming: Default::default(),
        }
    }
    pub fn with_subscriptions(mut self, subscriptions: Vec<Subscription>) -> Self {
        self.subscriptions = Arc::new(subscriptions);
        self
    }

    pub fn access(&self, identity: Identity) -> Endpoint {
        Arc::new(Access {
            app: self.clone(),
            identity,
        })
    }

    pub fn member_access(&self, token: &str) -> Result<Endpoint> {
        let grant = self.backends.member_token(token)?;
        Ok(Arc::new(crate::member::MemberAccess(self.clone(), grant)))
    }

    pub async fn authenticate(&self, token: &str) -> Result<Endpoint> {
        Ok(self.access(self.store.authenticate(token).await?))
    }

    pub async fn recover(&self) -> Result<()> {
        // The previous daemon's agent processes were not observed to exit.
        self.store
            .disconnect(None, "daemon restarted".into(), false)
            .await?;
        self.store.recover_works().await?;
        self.backends.recover().await?;
        for (target, content) in self.store.pending_deliveries().await? {
            self.queue_delivery(target, content);
        }
        Ok(())
    }
    pub async fn shutdown(&self) {
        self.backends.stop_all().await;
    }
}
#[derive(Clone)]
struct Access {
    app: Application,
    identity: Identity,
}
#[async_trait]
impl ManagementApi for Access {
    async fn info(&self) -> Result<Value> {
        Ok(management::server_info(&self.identity))
    }
    async fn execute(&self, action: Action) -> Result<Value> {
        if action.operation().verb() == "GET" {
            return self.dispatch(action).await;
        }
        // ManagementApi writes are owned by the daemon even if the HTTP/MCP caller leaves.
        let access = self.clone();
        tokio::spawn(async move { access.dispatch(action).await })
            .await
            .map_err(|e| Fault::internal(e.to_string()))?
    }

    async fn follow_events(&self, query: SessionEventsQuery) -> Result<EventStream> {
        super::observation::follow(self.app.store.clone(), self.identity.clone(), query).await
    }

    async fn device(&self, operation: DeviceOperation) -> Result<Value> {
        if self.identity.actor != Identity::owner().actor {
            return Err(Fault::new(
                ErrorKind::Forbidden,
                "this operation requires owner access",
            ));
        }
        match operation {
            DeviceOperation::List => self.app.store.devices().await,
            DeviceOperation::Create { name } => {
                let mut bytes = [0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut bytes);
                let token = hex::encode(bytes);
                let mut device = self.app.store.issue(name, &token).await?;
                device["token"] = json!(token);
                Ok(device)
            }
            DeviceOperation::Revoke { id } => self.app.store.revoke(id).await,
        }
    }
}
impl Access {
    async fn dispatch(&self, action: Action) -> Result<Value> {
        let store = &self.app.store;
        let backends = &self.app.backends;
        match action {
            Action::ListProjects(v) => store.list_projects(v.project_id).await,
            Action::ListSessions(v) => store.sessions(v.project_id).await,
            Action::GetSession(v) => store.snapshot(v.session_id).await,
            Action::GetSessionSubmission(v) => {
                let result = store.operation(v.submission_id).await?;
                if result["kind"] != "send" {
                    return Err(Fault::missing("submission not found"));
                }
                Ok(result)
            }
            Action::ListSessionEvents(v) => {
                let position = v.position();
                Ok(json!(
                    store
                        .events(v.session_id, position, v.limit.unwrap_or(64))
                        .await?
                ))
            }
            Action::ListInteractions(v) => store.interactions(v.project_id).await,
            Action::AnswerInteraction(v) => backends.answer(v, self.identity.clone()).await,
            Action::CreateSession(v) => {
                let launch = store.launch(v.project_id, v.agent_id).await?;
                let r = store
                    .register_open(launch, v.request_key, self.identity.clone())
                    .await?;
                if r.fresh {
                    backends.open(r.session, r.operation.clone());
                }
                store.operation(r.operation).await
            }
            Action::ResumeSession(v) => backends.resume(v.session_id, v.full_history).await,
            Action::CreateSessionSubmission(v) => {
                if let Some(previous) = store
                    .previous_submission(
                        v.session_id.clone(),
                        v.request_key.clone(),
                        v.content.clone(),
                    )
                    .await?
                {
                    return Ok(previous);
                }
                backends.validate_input(&v).await?;
                let r = store
                    .register_send(
                        v.session_id.clone(),
                        v.request_key.clone(),
                        v.content.clone(),
                        self.identity.clone(),
                    )
                    .await?;
                if r.fresh {
                    backends.send(v, r.operation.clone()).await?;
                }
                store.operation(r.operation).await
            }
            Action::CancelSession(v) => {
                backends
                    .control(
                        v.session_id,
                        Control {
                            connection_id: v.connection_id,
                            control_rev: v.control_rev,
                        },
                        "cancel",
                        self.identity.clone(),
                    )
                    .await
            }
            Action::CloseSession(v) => {
                backends
                    .control(
                        v.session_id,
                        Control {
                            connection_id: v.connection_id,
                            control_rev: v.control_rev,
                        },
                        "close",
                        self.identity.clone(),
                    )
                    .await
            }
            Action::CreateWork(v) => self.app.create_work(v, self.identity.clone()).await,
            Action::GetWork(v) => store.work(v.work_id).await,
            Action::CloseWork(v) => {
                self.app
                    .close_work(v.work_id, self.identity.clone(), None)
                    .await
            }
            Action::UpdateWorkResult(v) => {
                self.app
                    .publish_result(v, self.identity.clone(), None)
                    .await
            }
            Action::CreateWorkMessage(v) => {
                self.app.send_message(v, self.identity.clone(), None).await
            }
            Action::GetWorkMessage(v) => store.work_message(v.work_id, v.message_id, None).await,
            Action::ListWorkMessages(v) => {
                store
                    .work_messages(v.work_id, v.recipient_id, v.after, None)
                    .await
            }
            Action::GetWorkMemberContext(_) => Err(Fault::new(
                agentmux_core::ErrorKind::Forbidden,
                "a Work membership is required",
            )),
            Action::GetTree(v) => store.tree_view(v.work_id, TreeView::Tree).await,
            Action::ListTreeNodes(v) => store.tree_view(v.work_id, TreeView::Directory).await,
            Action::GetTreeNode(v) => {
                store
                    .tree_view(v.work_id, TreeView::Node(v.agent_instance_id))
                    .await
            }
            Action::GetSubtree(v) => {
                store
                    .tree_view(v.work_id, TreeView::Subtree(v.agent_instance_id))
                    .await
            }
            mutation @ (Action::CreateTree(_)
            | Action::ReplaceTree(_)
            | Action::DeleteTree(_)
            | Action::CreateTreeNode(_)
            | Action::UpdateTreeNode(_)
            | Action::DeleteTreeNode(_)
            | Action::DeleteSubtree(_)) => {
                crate::tree::write(&self.app, mutation, self.identity.clone()).await
            }
            Action::CreateWorkEntry(v) => self.app.append_entry(v, self.identity.clone()).await,
            Action::GetWorkEntry(v) => store.entry(v.work_id, v.entry_id).await,
            Action::ListWorkEntries(v) => store.entries(v.work_id, v.after).await,
            Action::CreateProjectEvent(v) => {
                self.app
                    .create_project_event(v, self.identity.clone())
                    .await
            }
            Action::GetProjectEvent(v) => store.project_event(v.project_id, v.event_id).await,
            Action::ListProjectEvents(v) => store.project_events(v.project_id, v.after).await,
            Action::ListWorks(v) => store.project_works(v.project_id, v.after).await,
        }
    }
}
