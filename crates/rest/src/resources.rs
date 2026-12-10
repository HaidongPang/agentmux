//! Resource categories in the published REST reference.
use super::Route;
use agentmux_core::api::Operation as Op;
use serde_json::{Value, json};

enum Resource {
    Work,
    AgentTree,
    TreeNode,
    WorkEntry,
    WorkMessage,
    WorkMember,
    Project,
    ProjectEvent,
    Session,
    SessionSubmission,
    SessionEvent,
    Interaction,
    ServerInfo,
    Device,
}

impl Resource {
    fn tag(&self) -> &'static str {
        match self {
            Self::Work => "Works",
            Self::AgentTree => "Agent Trees",
            Self::TreeNode => "Tree Nodes",
            Self::WorkEntry => "Work Entries",
            Self::WorkMessage => "Work Messages",
            Self::WorkMember => "Work Members",
            Self::Project => "Projects",
            Self::ProjectEvent => "Project Events",
            Self::Session => "Sessions",
            Self::SessionSubmission => "Session Submissions",
            Self::SessionEvent => "Session Events",
            Self::Interaction => "Interactions",
            Self::ServerInfo => "Server Info",
            Self::Device => "Devices",
        }
    }
}

use Resource::*;

const GROUPS: &[(&str, &[Resource])] = &[
    (
        "Work collaboration",
        &[
            Work,
            AgentTree,
            TreeNode,
            WorkEntry,
            WorkMessage,
            WorkMember,
        ],
    ),
    ("Projects and events", &[Project, ProjectEvent]),
    (
        "Agent sessions",
        &[Session, SessionSubmission, SessionEvent, Interaction],
    ),
    ("Daemon administration", &[ServerInfo, Device]),
];

pub(super) fn tag(route: Route) -> &'static str {
    let resource = match route {
        Route::GetServerInfo => ServerInfo,
        Route::ListDevices | Route::CreateDevice | Route::RevokeDevice => Device,
        Route::Management(op) => match op {
            Op::ListWorks | Op::CreateWork | Op::GetWork | Op::UpdateWorkResult | Op::CloseWork => {
                Work
            }
            Op::GetTree | Op::CreateTree | Op::ReplaceTree | Op::DeleteTree => AgentTree,
            Op::ListTreeNodes
            | Op::CreateTreeNode
            | Op::GetTreeNode
            | Op::UpdateTreeNode
            | Op::DeleteTreeNode
            | Op::GetSubtree
            | Op::DeleteSubtree => TreeNode,
            Op::CreateWorkEntry | Op::ListWorkEntries | Op::GetWorkEntry => WorkEntry,
            Op::CreateWorkMessage | Op::ListWorkMessages | Op::GetWorkMessage => WorkMessage,
            Op::GetWorkMemberContext => WorkMember,
            Op::ListProjects => Project,
            Op::CreateProjectEvent | Op::ListProjectEvents | Op::GetProjectEvent => ProjectEvent,
            Op::CreateSession
            | Op::ListSessions
            | Op::GetSession
            | Op::ResumeSession
            | Op::CancelSession
            | Op::CloseSession => Session,
            Op::CreateSessionSubmission | Op::GetSessionSubmission => SessionSubmission,
            Op::ListSessionEvents => SessionEvent,
            Op::ListInteractions | Op::AnswerInteraction => Interaction,
        },
    };
    resource.tag()
}

pub(super) fn navigation() -> (Vec<Value>, Vec<Value>) {
    let tags = GROUPS
        .iter()
        .flat_map(|(_, resources)| resources.iter())
        .map(|resource| json!({"name": resource.tag()}))
        .collect();

    let groups = GROUPS
        .iter()
        .map(|(name, resources)| {
            let tags: Vec<_> = resources.iter().map(Resource::tag).collect();
            json!({"name": name, "tags": tags})
        })
        .collect();

    (tags, groups)
}
