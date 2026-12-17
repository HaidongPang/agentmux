//! Storage operations at the server boundary. Each command owns its atomic write.

use crate::{
    Control, EventPage, Identity, Launch, Position, Result, WorkspaceMode, WorkspacePolicy,
    intake::ProjectEvent,
    tree::{TreeNodeInput, TreeNodePatch, TreePlan},
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::watch;

pub type StateStore = Arc<dyn StateRepository>;

#[derive(Clone, Debug)]
pub struct Registration {
    pub operation: String,
    pub session: String,
    pub fresh: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub launch: Launch,
    pub backend: Option<String>,
    pub connection: Option<String>,
    pub control_rev: i64,
    pub lifecycle: String,
}

pub struct Queued {
    pub ordinal: i64,
    pub message_id: String,
    pub content: Vec<Value>,
}

pub struct NewWork {
    pub id: String,
    /// Project, agent and profile revision of the member. The directory is the
    /// verified existing path or the reserved managed path, named by `workspace`.
    pub launch: Launch,
    pub key: String,
    /// Normalized creation request. Its digest decides whether a retry is identical.
    pub params: Value,
    pub content: Option<Vec<Value>>,
    pub retention_ms: i64,
    pub actor: Identity,
}

#[derive(Clone, Debug)]
pub struct WorkRegistration {
    pub work: String,
    pub fresh: bool,
    /// Member session and its open operation, when this call registered them.
    pub member: Option<(String, String)>,
}

/// What the daemon must know before it may reclaim a managed directory.
#[derive(Clone, Debug)]
pub struct CleanupTarget {
    pub project: String,
    pub path: PathBuf,
    pub workspace_state: String,
    /// Ownership record written when this Work's directory was provisioned.
    pub owner: Option<Value>,
    pub session: Option<String>,
    pub sessions: Vec<String>,
    /// The member or one of its child sessions is bound to a connection.
    pub in_use: bool,
    /// No backend process was ever started for the member, or the daemon
    /// observed every one of them exit.
    pub exit_observed: bool,
    pub due_at: i64,
    pub state: String,
    pub reason: Option<String>,
}

pub type MemberOpen = (String, String);

pub enum TreeView {
    Tree,
    Directory,
    Node(String),
    Subtree(String),
}

pub enum TreeChange {
    Install(TreePlan),
    Replace(TreePlan),
    Clear,
    Add(TreeNodeInput),
    Update(String, TreeNodePatch),
    Retire(String, bool),
}

pub struct TreeWrite {
    pub work: String,
    pub key: String,
    pub revision: Option<i64>,
    pub intent: Value,
    pub change: TreeChange,
    pub actor: Identity,
}

pub struct WorkTreeRequest {
    pub id: String,
    pub project: String,
    pub key: String,
    pub params: Value,
    pub mode: WorkspaceMode,
    pub directory: String,
    pub retention_ms: i64,
    pub plan: Option<TreePlan>,
    pub content: Option<Vec<Value>>,
    pub actor: Identity,
    pub event_assignment: Option<String>,
}

pub struct WorkTreeRegistration {
    pub work: String,
    pub fresh: bool,
    pub opens: Vec<MemberOpen>,
}

#[derive(Clone)]
pub struct EntryRequest {
    pub work: String,
    pub key: String,
    pub recipients: Option<Vec<String>>,
    pub content: Vec<Value>,
    pub actor: Identity,
}

pub struct EntryRegistration {
    pub receipt: Value,
    pub dispatch: Vec<Dispatch>,
}

pub struct Dispatch {
    pub session: String,
    pub operation: String,
    pub key: String,
}

#[derive(Clone)]
pub struct MemberGrant {
    pub work: String,
    pub member: String,
    pub session: String,
    pub connection: String,
}

impl MemberGrant {
    pub fn identity(&self) -> Identity {
        Identity {
            actor: format!("member:{}", self.member),
            credential_id: None,
        }
    }
}

pub struct NewMessage {
    pub work: String,
    pub recipient: String,
    pub request_key: String,
    pub text: String,
    pub actor: Identity,
    pub member: Option<MemberGrant>,
}

pub struct MessageRegistration {
    pub receipt: Value,
    pub content: Vec<Value>,
    pub dispatch: Vec<Dispatch>,
}

pub struct PublishResult {
    pub work: String,
    pub request_key: String,
    pub expected_revision: i64,
    pub text: String,
    pub actor: Identity,
    pub member: Option<MemberGrant>,
}

pub struct PlannedSubscription {
    pub id: String,
    pub correlation: Option<String>,
}

pub struct PendingEvent {
    pub assignment: String,
    pub project: String,
    pub subscription: String,
    pub event: ProjectEvent,
    pub actor: Identity,
}

// A single signature list keeps the port and the adapter's forwarding methods in sync.
#[doc(hidden)]
#[macro_export]
macro_rules! state_repository_methods {
    ($expand:ident) => {
        $expand! {
            // Project catalog
            async fn list_projects(&self, filter: Option<String>) -> Result<Value>;
            async fn workspace_policy(&self, project: String) -> Result<(PathBuf, WorkspacePolicy)>;
            async fn managed_roots(&self) -> Result<Vec<PathBuf>>;
            async fn authorize_launch(&self, launch: Launch) -> Result<()>;
            async fn launch(&self, project: String, agent: String) -> Result<Launch>;

            // Device credentials
            async fn issue(&self, name: String, token: &str) -> Result<Value>;
            async fn authenticate(&self, token: &str) -> Result<Identity>;
            async fn devices(&self) -> Result<Value>;
            async fn revoke(&self, id: String) -> Result<Value>;
            async fn device_active(&self, id: String) -> Result<bool>;

            // Sessions and dispatch journal
            async fn register_open(
                &self,
                launch: Launch,
                key: String,
                actor: Identity,
            ) -> Result<Registration>;
            async fn previous_submission(
                &self,
                s: String,
                key: String,
                content: Vec<Value>,
            ) -> Result<Option<Value>>;
            async fn register_send(
                &self,
                session: String,
                key: String,
                content: Vec<Value>,
                actor: Identity,
            ) -> Result<Registration>;
            async fn claim_control(
                &self,
                session: String,
                kind: &'static str,
                guard: Control,
                actor: Identity,
                close_rpc_id: Option<i64>,
            ) -> Result<(String, String)>;
            async fn session(&self, id: String) -> Result<Session>;
            async fn operation(&self, id: String) -> Result<Value>;
            async fn finish(&self, op: String, status: &'static str, result: Value) -> Result<()>;
            async fn attach(&self, session: String, conn: String, version: u8, info: Value) -> Result<()>;
            async fn activate(
                &self,
                session: String,
                conn: String,
                backend: String,
                version: u8,
                open_operation: Option<(String, String)>,
            ) -> Result<()>;
            async fn claim(
                &self,
                op: Option<String>,
                session: String,
                conn: String,
                method: String,
                wire: Option<(String, String)>,
            ) -> Result<String>;
            async fn end_attempt(
                &self,
                attempt: String,
                phase: &'static str,
                error: Option<String>,
            ) -> Result<()>;
            async fn settle_operation(
                &self,
                op: String,
                attempt: String,
                phase: &'static str,
                status: &'static str,
                result: Value,
            ) -> Result<()>;
            async fn disconnect(&self, conn: Option<String>, reason: String, exited: bool) -> Result<()>;
            async fn registered(&self, session: Option<String>) -> Result<Vec<Value>>;
            async fn fail_open(
                &self,
                s: String,
                op: String,
                status: &'static str,
                reason: String,
            ) -> Result<()>;
            async fn refuse_close(
                &self,
                s: String,
                conn: String,
                op: String,
                attempt: String,
                status: &'static str,
                body: Value,
            ) -> Result<()>;
            async fn close_session(
                &self,
                s: String,
                conn: String,
                op: String,
                attempt: String,
                phase: &'static str,
            ) -> Result<()>;
            async fn child_target(&self, s: String) -> Result<Option<(String, String, bool)>>;
            async fn bound_session(&self, connection: String, native: String) -> Result<Option<String>>;
            async fn take_legacy(&self, s: String, conn: String, number: String) -> Result<Option<Queued>>;
            async fn settled_legacy(&self, s: String, ordinal: i64, reason: Option<String>) -> Result<()>;
            async fn interactions(&self, p: String) -> Result<Value>;
            async fn ask(
                &self,
                s: String,
                c: String,
                wire: (String, String),
                kind: String,
                question: Value,
            ) -> Result<String>;
            async fn select_answer(&self, i: String, answer: Value, actor: Identity) -> Result<()>;
            async fn settle_answer(&self, i: String, written: bool) -> Result<()>;
            async fn withdraw(&self, c: String, wire: (String, String)) -> Result<Option<String>>;
            async fn sessions(&self, project: Option<String>) -> Result<Value>;
            async fn snapshot(&self, s: String) -> Result<Value>;
            async fn events(&self, s: String, position: Position, limit: u16) -> Result<EventPage>;
            async fn observe(&self, s: String, c: String, update: Value, version: u8) -> Result<()>;
            async fn start_replay(&self, s: String, c: String) -> Result<()>;
            async fn end_replay(&self, s: String, c: String, success: bool) -> Result<()>;

            // Work lifecycle and topology
            async fn existing_work(
                &self,
                project: String,
                key: String,
                params: Value,
            ) -> Result<Option<Value>>;
            async fn register_work(&self, new: NewWork) -> Result<WorkRegistration>;
            async fn bind_work(
                &self,
                work: String,
                launch: Launch,
                owner: Value,
            ) -> Result<Option<(String, String)>>;
            async fn fail_workspace(
                &self,
                work: String,
                state: &'static str,
                reason: String,
            ) -> Result<()>;
            async fn launching(&self, session: String) -> Result<()>;
            async fn released(&self, session: String) -> Result<()>;
            async fn project_works(&self, project: String, after: Option<i64>) -> Result<Value>;
            async fn work(&self, id: String) -> Result<Value>;
            async fn close_work_as(
                &self,
                work: String,
                actor: Identity,
                member: Option<MemberGrant>,
            ) -> Result<Value>;
            async fn cleanup_target(&self, work: String) -> Result<Option<CleanupTarget>>;
            async fn cleanup_due(&self) -> Result<Vec<String>>;
            async fn record_cleanup(
                &self,
                work: String,
                state: &'static str,
                reason: String,
                evidence: Value,
            ) -> Result<bool>;
            async fn recover_works(&self) -> Result<()>;
            async fn tree_view(&self, work: String, selector: TreeView) -> Result<Value>;
            async fn write_tree(&self, writ: TreeWrite) -> Result<(Value, Vec<MemberOpen>)>;
            async fn register_tree_work(&self, request: WorkTreeRequest) -> Result<WorkTreeRegistration>;
            async fn bind_tree_work(&self, id: String, owner: Value) -> Result<Vec<MemberOpen>>;
            async fn append_entry(&self, request: EntryRequest) -> Result<EntryRegistration>;
            async fn entry(&self, work: String, entry: String) -> Result<Value>;
            async fn entries(&self, work: String, after: Option<i64>) -> Result<Value>;
            async fn pending_deliveries(&self) -> Result<Vec<(Dispatch, Vec<Value>)>>;
            async fn reject_pending_delivery(&self, operation: String, reason: String) -> Result<()>;

            // Member collaboration
            async fn member_for_session(
                &self,
                session: String,
                connection: String,
            ) -> Result<Option<MemberGrant>>;
            async fn member_context(&self, grant: MemberGrant) -> Result<Value>;
            async fn member_directory(&self, grant: MemberGrant, work: String) -> Result<Value>;
            async fn member_work(&self, grant: MemberGrant, work: String) -> Result<Value>;
            async fn send_message(&self, request: NewMessage) -> Result<MessageRegistration>;
            async fn work_message(
                &self,
                work: String,
                message: String,
                grant: Option<MemberGrant>,
            ) -> Result<Value>;
            async fn work_messages(
                &self,
                work: String,
                recipient: Option<String>,
                after: Option<i64>,
                grant: Option<MemberGrant>,
            ) -> Result<Value>;
            async fn publish_result(&self, input: PublishResult) -> Result<Value>;

            // Event intake
            async fn admit_event(
                &self,
                project: String,
                event: ProjectEvent,
                actor: Identity,
                plans: Vec<PlannedSubscription>,
            ) -> Result<Value>;
            async fn project_event(&self, project: String, event: String) -> Result<Value>;
            async fn project_events(&self, project: String, after: Option<i64>) -> Result<Value>;
            async fn pending_events(&self) -> Result<Vec<PendingEvent>>;
            async fn event_work(&self, assignment: String) -> Result<Option<String>>;
            async fn settle_event(
                &self,
                assignment: String,
                outcome: std::result::Result<String, String>,
            ) -> Result<()>;
        }
    };
}

macro_rules! declare_repository {
    ($($method:tt)*) => {
        #[async_trait]
        pub trait StateRepository: Send + Sync {
            fn subscribe(&self) -> watch::Receiver<u64>;

            $($method)*
        }
    };
}

state_repository_methods!(declare_repository);
