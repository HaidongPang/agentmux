//! Route typed tree commands to the Work transaction, then start any new sessions.
use super::application::Application;
use crate::contract::Action;
use agentmux_core::persistence::{TreeChange, TreeWrite};
use agentmux_core::{Identity, Result};
use serde_json::Value;

pub(crate) async fn write(app: &Application, action: Action, actor: Identity) -> Result<Value> {
    let mut intent = action.arguments();
    let body = intent
        .as_object_mut()
        .expect("tree arguments are an object");
    body.remove("expectedTreeRevision");
    body.remove("requestKey");
    body.remove("workId");
    let (work, key, revision, change) = match action {
        Action::CreateTree(v) => (
            v.work_id,
            v.request_key,
            None,
            TreeChange::Install(v.tree.normalize()?),
        ),
        Action::ReplaceTree(v) => (
            v.work_id,
            v.request_key,
            v.expected_tree_revision,
            TreeChange::Replace(v.tree.normalize()?),
        ),
        Action::DeleteTree(v) => (
            v.work_id,
            v.request_key,
            v.expected_tree_revision,
            TreeChange::Clear,
        ),
        Action::CreateTreeNode(v) => (
            v.work_id,
            v.request_key,
            v.expected_tree_revision,
            TreeChange::Add(v.node),
        ),
        Action::UpdateTreeNode(v) => (
            v.work_id,
            v.request_key,
            v.expected_tree_revision,
            TreeChange::Update(v.agent_instance_id, v.patch),
        ),
        Action::DeleteTreeNode(v) => (
            v.work_id,
            v.request_key,
            v.expected_tree_revision,
            TreeChange::Retire(v.agent_instance_id, false),
        ),
        Action::DeleteSubtree(v) => (
            v.work_id,
            v.request_key,
            v.expected_tree_revision,
            TreeChange::Retire(v.agent_instance_id, true),
        ),
        _ => unreachable!("write requires a tree mutation"),
    };
    let (receipt, opens) = app
        .store
        .write_tree(TreeWrite {
            work,
            key,
            revision,
            intent,
            change,
            actor,
        })
        .await?;
    app.open_batch(opens);
    Ok(receipt)
}
