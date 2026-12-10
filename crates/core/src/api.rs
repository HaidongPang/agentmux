use crate::{
    Cursor, Fault, Position, Result, WorkspaceMode,
    tree::{TreeNodeInput, TreeNodePatch, TreeSpec},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const RELEASE: &str = env!("CARGO_PKG_VERSION");
pub const SERVER_VERSION: &str = "agentmux-server-version";
pub const EXPECTED_VERSION: &str = "agentmux-expected-server-version";

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectFilter {
    pub project_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSessionInput {
    pub project_id: String,
    pub agent_id: String,
    pub request_key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionRef {
    pub session_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResumeSessionInput {
    pub session_id: String,
    #[serde(default)]
    pub full_history: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSessionSubmissionInput {
    pub session_id: String,
    pub request_key: String,
    pub content: Vec<Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSubmissionRef {
    pub submission_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SessionEventOffset {
    Cursor(Cursor),
    Sequence(i64),
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionEventsQuery {
    pub session_id: String,
    pub after: Option<SessionEventOffset>,
    pub limit: Option<u16>,
}
impl SessionEventsQuery {
    pub fn position(&self) -> Position {
        match &self.after {
            Some(SessionEventOffset::Cursor(cursor)) => Position::Cursor(cursor.clone()),
            Some(SessionEventOffset::Sequence(sequence)) => Position::Sequence(*sequence),
            None => Position::Start,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRef {
    pub project_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerInteractionInput {
    pub interaction_id: String,
    pub option: Option<String>,
    pub data: Option<Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionControlInput {
    pub session_id: String,
    pub connection_id: String,
    pub control_rev: i64,
}
/// Where the member of a new Work runs. Without a selection the project
/// default applies, which is the project root unless the daemon configures otherwise.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSelection {
    /// `existing` binds a directory already on the daemon host. `managed` asks
    /// the daemon for an independent checkout owned by this Work.
    pub mode: WorkspaceMode,
    /// Absolute path on the daemon host. Only `existing` takes a path.
    pub path: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWorkInput {
    pub project_id: String,
    pub agent_id: Option<String>,
    pub tree: Option<TreeSpec>,
    /// Owns the Work and its first input. A retry with the same key and arguments returns the original Work.
    pub request_key: String,
    pub workspace: Option<WorkspaceSelection>,
    /// Ordered ACP content blocks delivered to the member once its session is active.
    pub content: Option<Vec<Value>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkRef {
    pub work_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkResultText {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateWorkResultInput {
    pub work_id: String,
    pub request_key: String,
    pub expected_revision: Option<i64>,
    pub result: WorkResultText,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWorkMessageInput {
    pub work_id: String,
    pub recipient_id: String,
    pub request_key: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkMessageRef {
    pub work_id: String,
    pub message_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkMessagesQuery {
    pub work_id: String,
    pub recipient_id: Option<String>,
    pub after: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberContextInput {}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateTreeInput {
    pub work_id: String,
    pub request_key: String,
    pub tree: TreeSpec,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaceTreeInput {
    pub work_id: String,
    pub request_key: String,
    pub expected_tree_revision: Option<i64>,
    pub tree: TreeSpec,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteTreeInput {
    pub work_id: String,
    pub request_key: String,
    pub expected_tree_revision: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeNodeRef {
    pub work_id: String,
    pub agent_instance_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateTreeNodeInput {
    pub work_id: String,
    pub request_key: String,
    pub expected_tree_revision: Option<i64>,
    pub node: TreeNodeInput,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateTreeNodeInput {
    pub work_id: String,
    pub agent_instance_id: String,
    pub request_key: String,
    pub expected_tree_revision: Option<i64>,
    pub patch: TreeNodePatch,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteTreeTargetInput {
    pub work_id: String,
    pub agent_instance_id: String,
    pub request_key: String,
    pub expected_tree_revision: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWorkEntryInput {
    pub work_id: String,
    pub request_key: String,
    pub recipients: Option<Vec<String>>,
    pub content: Vec<Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkEntryRef {
    pub work_id: String,
    pub entry_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkEntriesQuery {
    pub work_id: String,
    pub after: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateProjectEventInput {
    pub project_id: String,
    pub event: crate::intake::ProjectEvent,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectEventRef {
    pub project_id: String,
    pub event_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectPageQuery {
    pub project_id: String,
    pub after: Option<i64>,
}

/// Per-operation metadata stays next to its input type for CLI, HTTP and MCP.
macro_rules! operations {
    ($( $variant:ident ($input:ty), $verb:literal, $tool:literal, $path:literal, $desc:literal; )+) => {
        #[derive(Debug,Clone,Serialize,Deserialize)]
        #[serde(tag="operation", content="arguments")]
        pub enum Action { $(#[serde(rename=$tool)] $variant($input)),+ }
        #[derive(Clone,Copy,Debug,PartialEq,Eq)]
        pub enum Operation { $($variant),+ }
        impl Action {
            pub fn operation(&self)->Operation {match self {$(Self::$variant(_)=>Operation::$variant),+}}
            pub fn arguments(&self)->Value { match self {$(Self::$variant(v)=>serde_json::to_value(v).expect("management inputs serialize")),+} }
        }
        impl Operation {
            pub const ALL: &'static [Operation]=&[$(Self::$variant),+];
            pub fn id(self)->&'static str {match self {$(Self::$variant=>stringify!($variant)),+}}
            pub fn tool_name(self)->&'static str {match self {$(Self::$variant=>$tool),+}}
            pub fn verb(self)->&'static str {match self {$(Self::$variant=>$verb),+}}
            pub fn path(self)->&'static str {match self {$(Self::$variant=>$path),+}}
            pub fn description(self)->&'static str {match self {$(Self::$variant=>$desc),+}}
            pub fn input_schema(self)->Value {match self {$(Self::$variant=>serde_json::to_value(schemars::schema_for!($input)).expect("schema serializes")),+}}
            pub fn decode(self,args:Value)->Result<Action> {
                match self {$(Self::$variant=>serde_json::from_value(args).map(Action::$variant)),+}.map_err(|e|Fault::invalid(e.to_string()))
            }
        }
    }
}
operations! {
    ListProjects(ProjectFilter), "GET", "agentmux_list_projects", "/projects", "List configured projects and their agents.";
    CreateSession(CreateSessionInput), "POST", "agentmux_create_session", "/sessions", "Create a session using a stable request key.";
    ListSessions(ProjectFilter), "GET", "agentmux_list_sessions", "/sessions", "List persisted sessions.";
    GetSession(SessionRef), "GET", "agentmux_get_session", "/sessions/{sessionId}", "Read a complete session snapshot and cursor.";
    ResumeSession(ResumeSessionInput), "POST", "agentmux_resume_session", "/sessions/{sessionId}/resume", "Reconnect the original session and synchronize its state.";
    CreateSessionSubmission(CreateSessionSubmissionInput), "POST", "agentmux_create_session_submission", "/sessions/{sessionId}/submissions", "Submit ordered ACP content blocks with an idempotency key.";
    GetSessionSubmission(SessionSubmissionRef), "GET", "agentmux_get_session_submission", "/submissions/{submissionId}", "Look up a submission and its acceptance evidence.";
    ListSessionEvents(SessionEventsQuery), "GET", "agentmux_list_session_events", "/sessions/{sessionId}/events", "Read committed events. On view_replaced fetch a new session snapshot.";
    ListInteractions(ProjectRef), "GET", "agentmux_list_interactions", "/interactions", "List pending requests in a project, including login requests.";
    AnswerInteraction(AnswerInteractionInput), "POST", "agentmux_answer_interaction", "/interactions/{interactionId}/answer", "Answer a pending permission or elicitation on its original connection.";
    CancelSession(SessionControlInput), "POST", "agentmux_cancel_session", "/sessions/{sessionId}/cancel", "Send a foreground cancellation to the observed control target.";
    CloseSession(SessionControlInput), "POST", "agentmux_close_session", "/sessions/{sessionId}/close", "Close a live session while preserving its recorded history.";
    CreateWork(CreateWorkInput), "POST", "agentmux_create_work", "/works", "Create a Work with an optional Agent tree and first Entry.";
    GetWork(WorkRef), "GET", "agentmux_get_work", "/works/{workId}", "Read the Work snapshot with its workspace, tree revision and conclusion.";
    UpdateWorkResult(UpdateWorkResultInput), "PATCH", "agentmux_update_work_result", "/works/{workId}", "Publish the Work conclusion at an observed revision. Keep the Work open.";
    CloseWork(WorkRef), "POST", "agentmux_close_work", "/works/{workId}/close", "Close intake for a Work. An existing directory is kept and a clean managed checkout is reclaimed.";
    GetTree(WorkRef), "GET", "agentmux_get_tree", "/works/{workId}/tree", "Read the Agent tree of a Work.";
    CreateTree(CreateTreeInput), "PUT", "agentmux_create_tree", "/works/{workId}/tree", "Install a tree in an active Work without a live tree.";
    ReplaceTree(ReplaceTreeInput), "PUT", "agentmux_replace_tree", "/works/{workId}/tree", "Replace the tree, optionally retaining identified members.";
    DeleteTree(DeleteTreeInput), "DELETE", "agentmux_delete_tree", "/works/{workId}/tree", "Retire every member in the live tree.";
    ListTreeNodes(WorkRef), "GET", "agentmux_list_tree_nodes", "/works/{workId}/tree/nodes", "List the live member IDs and responsibilities.";
    CreateTreeNode(CreateTreeNodeInput), "POST", "agentmux_create_tree_node", "/works/{workId}/tree/nodes", "Add a configured agent to the Work tree.";
    GetTreeNode(TreeNodeRef), "GET", "agentmux_get_tree_node", "/works/{workId}/tree/nodes/{agentInstanceId}", "Read one live member.";
    UpdateTreeNode(UpdateTreeNodeInput), "PATCH", "agentmux_update_tree_node", "/works/{workId}/tree/nodes/{agentInstanceId}", "Edit a member or move its branch.";
    DeleteTreeNode(DeleteTreeTargetInput), "DELETE", "agentmux_delete_tree_node", "/works/{workId}/tree/nodes/{agentInstanceId}", "Retire a leaf member.";
    GetSubtree(TreeNodeRef), "GET", "agentmux_get_subtree", "/works/{workId}/tree/nodes/{agentInstanceId}/subtree", "Read the selected member and its descendants.";
    DeleteSubtree(DeleteTreeTargetInput), "DELETE", "agentmux_delete_subtree", "/works/{workId}/tree/nodes/{agentInstanceId}/subtree", "Retire a member and its descendants.";
    CreateWorkEntry(CreateWorkEntryInput), "POST", "agentmux_create_work_entry", "/works/{workId}/entries", "Submit input to specific members or all current roots.";
    GetWorkEntry(WorkEntryRef), "GET", "agentmux_get_work_entry", "/works/{workId}/entries/{entryId}", "Read the entry and its per-member delivery evidence.";
    ListWorkEntries(WorkEntriesQuery), "GET", "agentmux_list_work_entries", "/works/{workId}/entries", "List admitted entries in order.";
    CreateWorkMessage(CreateWorkMessageInput), "POST", "agentmux_create_work_message", "/works/{workId}/messages", "Send a durable message to a live member ID in this Work.";
    GetWorkMessage(WorkMessageRef), "GET", "agentmux_get_work_message", "/works/{workId}/messages/{messageId}", "Read a message and its delivery evidence.";
    ListWorkMessages(WorkMessagesQuery), "GET", "agentmux_list_work_messages", "/works/{workId}/messages", "Read messages after a mailbox cursor. A member reads its own inbox.";
    GetWorkMemberContext(MemberContextInput), "GET", "agentmux_get_work_member_context", "/member/context", "Read your own Work, member ID, responsibility and result permission.";
    CreateProjectEvent(CreateProjectEventInput), "POST", "agentmux_create_project_event", "/projects/{projectId}/events", "Record a normalized event and schedule its subscriptions.";
    GetProjectEvent(ProjectEventRef), "GET", "agentmux_get_project_event", "/projects/{projectId}/events/{eventId}", "Read an event with its subscription decisions and deliveries.";
    ListProjectEvents(ProjectPageQuery), "GET", "agentmux_list_project_events", "/projects/{projectId}/events", "List recorded events and their decisions.";
    ListWorks(ProjectPageQuery), "GET", "agentmux_list_works", "/projects/{projectId}/works", "List Works in a project.";
}

impl Operation {
    /// Work routes live directly under `/api`. Session routes keep their `/api/v1` prefix.
    pub fn base(self) -> &'static str {
        if self.path().starts_with("/works") || self.path().starts_with("/projects") {
            "/api"
        } else {
            "/api/v1"
        }
    }

    pub fn path_parameters(self) -> impl Iterator<Item = &'static str> {
        self.path()
            .split('/')
            .filter_map(|segment| segment.strip_prefix('{')?.strip_suffix('}'))
    }

    pub fn tree_operation(self) -> bool {
        self.path().contains("/tree")
    }

    pub fn allowed_member(self) -> bool {
        matches!(
            self,
            Self::GetWorkMemberContext
                | Self::ListTreeNodes
                | Self::GetWork
                | Self::CreateWorkMessage
                | Self::GetWorkMessage
                | Self::ListWorkMessages
                | Self::UpdateWorkResult
                | Self::CloseWork
        )
    }

    pub fn write_validator(self) -> Option<(&'static str, &'static str)> {
        if self.tree_operation() && self.verb() != "GET" {
            Some(("tree", "expectedTreeRevision"))
        } else if self == Self::UpdateWorkResult {
            Some(("work", "expectedRevision"))
        } else {
            None
        }
    }

    pub fn body_field(self) -> Option<&'static str> {
        match self {
            Self::CreateTree | Self::ReplaceTree => Some("tree"),
            Self::CreateTreeNode => Some("node"),
            Self::UpdateTreeNode => Some("patch"),
            Self::CreateProjectEvent => Some("event"),
            _ => None,
        }
    }
    /// Success schemas describe the stable management fields. Backend-specific
    /// evidence and future optional fields may accompany them.
    pub fn output_schema(self) -> Value {
        use serde_json::json;
        let object = json!({"type":"object"});
        let array = json!({"type":"array","items":object});
        let string = json!({"type":"string"});
        let (properties, required) = match self {
            Self::ListProjects => (json!({"projects":array}), vec!["projects"]),
            Self::ListSessions => (json!({"sessions":array}), vec!["sessions"]),
            Self::ListInteractions => (json!({"interactions":array}), vec!["interactions"]),
            Self::GetSession | Self::ResumeSession => (
                json!({
                    "sessionId":string,"projectId":string,"agentId":string,"lifecycle":string,
                    "connectionId":{"type":["string","null"]},"controlRev":{"type":"integer"},
                    "foreground":object,"entities":array,"interactions":array,"operations":array,
                    "viewGeneration":{"type":"integer"},"cursor":object
                }),
                vec![
                    "sessionId",
                    "projectId",
                    "agentId",
                    "lifecycle",
                    "connectionId",
                    "controlRev",
                    "foreground",
                    "entities",
                    "interactions",
                    "operations",
                    "viewGeneration",
                    "cursor",
                ],
            ),
            Self::ListSessionEvents => (
                json!({"events":array,"nextCursor":object}),
                vec!["events", "nextCursor"],
            ),
            Self::AnswerInteraction => (
                json!({"interactionId":string,"status":string}),
                vec!["interactionId", "status"],
            ),
            Self::CreateWork | Self::GetWork | Self::UpdateWorkResult | Self::CloseWork => (
                json!({
                    "workId":string,"projectId":string,"state":string,"workspace":object,
                    "member":object,"initialInput":{"type":["object","null"]},
                    "closedAt":{"type":["integer","null"]},
                    "revision":{"type":"integer"}, "latestEntryId":{"type":["string","null"]},
                    "result":{"type":["object","null"],"properties":{
                        "text":string,"entryId":{"type":["string","null"]},
                        "submittedBy":object,"submittedAt":{"type":"integer"}
                    },"required":["text","entryId","submittedBy","submittedAt"]}
                }),
                vec![
                    "workId",
                    "projectId",
                    "state",
                    "workspace",
                    "member",
                    "initialInput",
                    "revision",
                    "latestEntryId",
                    "result",
                ],
            ),
            Self::GetTree | Self::ListTreeNodes | Self::GetSubtree => (
                json!({"workId":string,"treeRevision":{"type":"integer"},"nodes":array}),
                vec!["workId", "treeRevision", "nodes"],
            ),
            Self::GetTreeNode | Self::CreateTreeNode | Self::UpdateTreeNode => (
                json!({"workId":string,"treeRevision":{"type":"integer"},"node":object}),
                vec!["workId", "treeRevision", "node"],
            ),
            Self::CreateTree | Self::ReplaceTree => (
                json!({"tree":object,"keyMap":object}),
                vec!["tree", "keyMap"],
            ),
            Self::DeleteTree | Self::DeleteTreeNode | Self::DeleteSubtree => (
                json!({"workId":string,"treeRevision":{"type":"integer"}}),
                vec!["workId", "treeRevision"],
            ),
            Self::CreateWorkEntry | Self::GetWorkEntry => (
                json!({"workId":string,"entryId":string,"deliveries":array}),
                vec!["workId", "entryId", "deliveries"],
            ),
            Self::ListWorkEntries => (
                json!({"entries":array,"nextAfter":{"type":"integer"}}),
                vec!["entries", "nextAfter"],
            ),
            Self::CreateWorkMessage | Self::GetWorkMessage => (
                json!({"workId":string,"messageId":string,"senderId":{"type":["string","null"]},
                    "recipientId":string,"text":string,"entryId":string,"delivery":object,
                    "createdBy":object,"createdAt":{"type":"integer"}}),
                vec![
                    "workId",
                    "messageId",
                    "senderId",
                    "recipientId",
                    "text",
                    "entryId",
                    "delivery",
                    "createdBy",
                    "createdAt",
                ],
            ),
            Self::ListWorkMessages => (
                json!({"messages":array,"nextAfter":{"type":"integer"}}),
                vec!["messages", "nextAfter"],
            ),
            Self::GetWorkMemberContext => (
                json!({"workId":string,"agentInstanceId":string,"name":string,"responsibility":string,
                    "canPublishResult":{"type":"boolean"}}),
                vec![
                    "workId",
                    "agentInstanceId",
                    "name",
                    "responsibility",
                    "canPublishResult",
                ],
            ),
            Self::CreateProjectEvent | Self::GetProjectEvent => (
                json!({"eventId":string,"event":object,"dispositions":array}),
                vec!["eventId", "event", "dispositions"],
            ),
            Self::ListProjectEvents => (
                json!({"events":array,"nextAfter":{"type":"integer"}}),
                vec!["events", "nextAfter"],
            ),
            Self::ListWorks => (
                json!({"works":array,"nextAfter":{"type":"integer"}}),
                vec!["works", "nextAfter"],
            ),
            Self::CreateSession
            | Self::CreateSessionSubmission
            | Self::GetSessionSubmission
            | Self::CancelSession
            | Self::CloseSession => {
                let mut props = json!({"operationId":string,"sessionId":string,"kind":string,"status":string,"messageId":{"type":["string","null"]}});
                let mut required = vec!["operationId", "sessionId", "kind", "status"];
                if matches!(
                    self,
                    Self::CreateSessionSubmission | Self::GetSessionSubmission
                ) {
                    props["submissionId"] = string;
                    required.push("submissionId");
                }
                (props, required)
            }
        };
        json!({"type":"object","properties":properties,"required":required})
    }
}

pub fn etag(kind: &str, path: &str, revision: i64) -> String {
    use sha2::{Digest, Sha256};
    let scope = hex::encode(Sha256::digest(path.as_bytes()));
    format!("\"{kind}-{revision}-{scope}\"")
}

pub fn etag_revision(kind: &str, tag: &str) -> Option<i64> {
    let body = tag
        .strip_prefix('"')?
        .strip_suffix('"')?
        .strip_prefix(kind)?
        .strip_prefix('-')?;
    let (revision, _) = body.split_once('-')?;
    revision.parse().ok()
}
