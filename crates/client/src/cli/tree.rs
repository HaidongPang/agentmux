use super::{key, read_json};
use crate::contract::*;
use agentmux_core::tree::{TreeNodeInput, TreeNodePatch};
use anyhow::Result;
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub(super) struct TreeCondition {
    #[arg(long)]
    request_key: Option<String>,
    #[arg(long)]
    if_revision: Option<i64>,
}
#[derive(Subcommand)]
pub(super) enum TreeCommands {
    Get {
        work: String,
    },
    Create {
        work: String,
        #[arg(long)]
        spec: PathBuf,
        #[arg(long)]
        request_key: Option<String>,
    },
    Replace {
        work: String,
        #[arg(long)]
        spec: PathBuf,
        #[command(flatten)]
        condition: TreeCondition,
    },
    Delete {
        work: String,
        #[command(flatten)]
        condition: TreeCondition,
    },
    #[command(subcommand)]
    Node(NodeCommands),
    #[command(subcommand)]
    Subtree(SubtreeCommands),
}
#[derive(Subcommand)]
pub(super) enum NodeCommands {
    List {
        work: String,
    },
    Get {
        work: String,
        member: String,
    },
    Create {
        work: String,
        #[arg(long)]
        agent: String,
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        responsibility: Option<String>,
        #[arg(long)]
        subtree_name: Option<String>,
        #[command(flatten)]
        condition: TreeCondition,
    },
    Update {
        work: String,
        member: String,
        #[arg(long, conflicts_with = "root")]
        parent: Option<String>,
        #[arg(long)]
        root: bool,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        responsibility: Option<String>,
        #[arg(long, conflicts_with = "clear_subtree_name")]
        subtree_name: Option<String>,
        #[arg(long)]
        clear_subtree_name: bool,
        #[command(flatten)]
        condition: TreeCondition,
    },
    Delete {
        work: String,
        member: String,
        #[command(flatten)]
        condition: TreeCondition,
    },
}
#[derive(Subcommand)]
pub(super) enum SubtreeCommands {
    Get {
        work: String,
        member: String,
    },
    Delete {
        work: String,
        member: String,
        #[command(flatten)]
        condition: TreeCondition,
    },
}
impl TreeCommands {
    pub(super) fn action(self) -> Result<Action> {
        Ok(match self {
            Self::Get { work } => Action::GetTree(WorkRef { work_id: work }),
            Self::Create {
                work,
                spec,
                request_key,
            } => Action::CreateTree(CreateTreeInput {
                work_id: work,
                tree: read_json(spec)?,
                request_key: key(request_key),
            }),
            Self::Replace {
                work,
                spec,
                condition,
            } => Action::ReplaceTree(ReplaceTreeInput {
                work_id: work,
                tree: read_json(spec)?,
                request_key: key(condition.request_key),
                expected_tree_revision: condition.if_revision,
            }),
            Self::Delete { work, condition } => Action::DeleteTree(DeleteTreeInput {
                work_id: work,
                request_key: key(condition.request_key),
                expected_tree_revision: condition.if_revision,
            }),
            Self::Node(NodeCommands::List { work }) => {
                Action::ListTreeNodes(WorkRef { work_id: work })
            }
            Self::Node(NodeCommands::Get { work, member }) => Action::GetTreeNode(TreeNodeRef {
                work_id: work,
                agent_instance_id: member,
            }),
            Self::Node(NodeCommands::Create {
                work,
                agent,
                parent,
                name,
                responsibility,
                subtree_name,
                condition,
            }) => Action::CreateTreeNode(CreateTreeNodeInput {
                work_id: work,
                request_key: key(condition.request_key),
                expected_tree_revision: condition.if_revision,
                node: TreeNodeInput {
                    agent_id: agent,
                    parent_id: parent,
                    name,
                    responsibility,
                    subtree_name,
                },
            }),
            Self::Node(NodeCommands::Update {
                work,
                member,
                parent,
                root,
                name,
                responsibility,
                subtree_name,
                clear_subtree_name,
                condition,
            }) => Action::UpdateTreeNode(UpdateTreeNodeInput {
                work_id: work,
                agent_instance_id: member,
                request_key: key(condition.request_key),
                expected_tree_revision: condition.if_revision,
                patch: TreeNodePatch {
                    parent_id: if root { Some(None) } else { parent.map(Some) },
                    name,
                    responsibility,
                    subtree_name: if clear_subtree_name {
                        Some(None)
                    } else {
                        subtree_name.map(Some)
                    },
                },
            }),
            Self::Node(NodeCommands::Delete {
                work,
                member,
                condition,
            }) => Action::DeleteTreeNode(DeleteTreeTargetInput {
                work_id: work,
                agent_instance_id: member,
                request_key: key(condition.request_key),
                expected_tree_revision: condition.if_revision,
            }),
            Self::Subtree(SubtreeCommands::Get { work, member }) => {
                Action::GetSubtree(TreeNodeRef {
                    work_id: work,
                    agent_instance_id: member,
                })
            }
            Self::Subtree(SubtreeCommands::Delete {
                work,
                member,
                condition,
            }) => Action::DeleteSubtree(DeleteTreeTargetInput {
                work_id: work,
                agent_instance_id: member,
                request_key: key(condition.request_key),
                expected_tree_revision: condition.if_revision,
            }),
        })
    }
}
