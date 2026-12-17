//! Work tree storage. Parent links organize members, while sessions and deliveries
//! have their own identity and survive a change of ancestry.
use crate::{
    Store, catalog, entries, now, payload,
    sessions::{self, RequestKey},
};
pub(crate) use agentmux_core::persistence::{
    MemberOpen, TreeChange, TreeView, TreeWrite, WorkTreeRegistration, WorkTreeRequest,
};
use agentmux_core::{
    ErrorKind, Fault, Identity, Result, WorkspaceGrant, WorkspaceMode, id,
    tree::{TreeNodeInput, TreeNodePatch, TreeNodeSpec, TreePlan},
    validate_key,
};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    agent_instance_id: String,
    agent_id: String,
    parent_id: Option<String>,
    name: String,
    responsibility: String,
    subtree_name: Option<String>,
    session_id: Option<String>,
}

pub(crate) struct Scope {
    pub work: String,
    pub project: String,
    pub active: bool,
    pub binding: String,
    pub path: String,
    pub mode: WorkspaceMode,
    pub revision: i64,
}

pub(crate) fn scope(db: &Connection, work: &str) -> DbResult<Scope> {
    db.query_row(
        "SELECT project_id, state, workspace_state, workspace_path, workspace_mode, tree_revision FROM works WHERE id=?",
        [work],
        |r| Ok(Scope {
            work: work.to_owned(),
            project: r.get(0)?,
            active: r.get::<_, String>(1)? == "active",
            binding: r.get(2)?,
            path: r.get(3)?,
            mode: if r.get::<_, String>(4)? == "managed" { WorkspaceMode::Managed } else { WorkspaceMode::Existing },
            revision: r.get(5)?,
        }),
    ).optional()?.ok_or_else(|| Fault::missing("work not found").into())
}

impl Scope {
    pub(crate) fn require_active(&self) -> DbResult<()> {
        if !self.active {
            return Err(Fault::conflict("work is closed").into());
        }
        Ok(())
    }
    pub(crate) fn require_ready(&self) -> DbResult<()> {
        if self.binding != "ready" {
            return Err(Fault::conflict("work workspace is not ready").into());
        }
        Ok(())
    }
}

fn members(db: &Connection, work: &str) -> DbResult<Vec<Member>> {
    let mut query = db.prepare(
        "SELECT id, agent_id, parent_id, name, responsibility, subtree_name, session_id FROM work_nodes
         WHERE work_id=? AND retired_at IS NULL ORDER BY rowid",
    )?;
    Ok(query
        .query_map([work], |r| {
            Ok(Member {
                agent_instance_id: r.get(0)?,
                agent_id: r.get(1)?,
                parent_id: r.get(2)?,
                name: r.get(3)?,
                responsibility: r.get(4)?,
                subtree_name: r.get(5)?,
                session_id: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn checked<'a>(nodes: &'a [Member], member: &str) -> DbResult<&'a Member> {
    nodes
        .iter()
        .find(|node| node.agent_instance_id == member)
        .ok_or_else(|| Fault::missing("member not found in this Work").into())
}

fn descendants<'a>(nodes: &'a [Member], root: &str) -> HashSet<&'a str> {
    let mut children = BTreeMap::<&str, Vec<&str>>::new();
    for node in nodes {
        if let Some(parent) = node.parent_id.as_deref() {
            children
                .entry(parent)
                .or_default()
                .push(&node.agent_instance_id);
        }
    }
    let Some(root) = nodes.iter().find(|node| node.agent_instance_id == root) else {
        return HashSet::new();
    };
    let mut todo = vec![root.agent_instance_id.as_str()];
    let mut seen = HashSet::new();
    while let Some(node) = todo.pop() {
        if seen.insert(node)
            && let Some(children) = children.get(node)
        {
            todo.extend(children);
        }
    }
    seen
}

pub(crate) fn view(db: &Connection, work: &Scope, selector: TreeView) -> DbResult<Value> {
    let nodes = members(db, &work.work)?;
    if nodes.is_empty() {
        return Err(Fault::missing("work has no live tree").into());
    }
    let (id, revision) = (&work.work, work.revision);
    Ok(match selector {
        TreeView::Tree => json!({"workId":id,"treeRevision":revision,"nodes":nodes}),
        TreeView::Directory => {
            let nodes = nodes
                .iter()
                .map(|node| {
                    let mut record = json!(node);
                    record["registeredTaskIds"] = json!([]);
                    record
                })
                .collect::<Vec<_>>();
            json!({"workId":id,"treeRevision":revision,"nodes":nodes})
        }
        TreeView::Node(id_in_tree) => {
            json!({"workId":id,"treeRevision":revision,"node":checked(&nodes, &id_in_tree)?})
        }
        TreeView::Subtree(root) => {
            checked(&nodes, &root)?;
            let branch = descendants(&nodes, &root);
            let nodes = nodes
                .iter()
                .filter(|n| branch.contains(n.agent_instance_id.as_str()))
                .collect::<Vec<_>>();
            json!({"workId":id,"treeRevision":revision,"rootId":root,"nodes":nodes})
        }
    })
}

fn insert_node(db: &Connection, work: &Scope, member: &str, node: &TreeNodeInput) -> DbResult<()> {
    let (name, role): (String, String) = db.query_row(
        "SELECT display_name, role FROM agents WHERE project_id=? AND id=? AND archived_at IS NULL",
        params![work.project, node.agent_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?.ok_or_else(|| Fault::missing("configured agent not found in this project"))?;
    catalog::launch(db, &work.project, &node.agent_id)?;
    let name = node.name.as_deref().unwrap_or(&name);
    if name.trim().is_empty()
        || node
            .subtree_name
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
    {
        return Err(Fault::invalid("member and subtree names must not be empty").into());
    }
    db.execute(
        "INSERT INTO work_nodes(id,work_id,project_id,agent_id,parent_id,name,responsibility,subtree_name)
         VALUES(?,?,?,?,?,?,?,?)",
        params![member, work.work, work.project, node.agent_id, node.parent_id, name,
            node.responsibility.as_deref().unwrap_or(&role), node.subtree_name],
    )?;
    Ok(())
}

/// The original single-agent constructor uses the same live node directory.
pub(crate) fn seed_single(db: &Connection, work: &str, agent: &str) -> DbResult<()> {
    let scope = scope(db, work)?;
    insert_node(
        db,
        &scope,
        &id(),
        &TreeNodeInput {
            agent_id: agent.into(),
            ..Default::default()
        },
    )?;
    db.execute("UPDATE works SET tree_revision=1 WHERE id=?", [work])?;
    Ok(())
}

pub(crate) fn open_members(
    db: &Connection,
    dir: &Path,
    work: &Scope,
    actor: &Identity,
) -> DbResult<Vec<MemberOpen>> {
    let nodes = members(db, &work.work)?;
    let mut opens = Vec::new();
    if !work.active || work.binding != "ready" {
        return Ok(opens);
    }
    for member in nodes.into_iter().filter(|m| m.session_id.is_none()) {
        let mut launch = catalog::launch(db, &work.project, &member.agent_id)?;
        launch.directory = work.path.clone().into();
        launch.workspace = Some(WorkspaceGrant {
            work_id: work.work.clone(),
            mode: work.mode,
        });
        let registration = sessions::open_session(
            db,
            dir,
            &launch,
            RequestKey {
                scope: &member.agent_instance_id,
                value: Some("member-open"),
            },
            &json!({"workId":work.work,"agentInstanceId":member.agent_instance_id,"agentId":member.agent_id}),
            actor,
        )?;
        db.execute(
            "UPDATE work_nodes SET session_id=?2,open_operation_id=?3 WHERE id=?1",
            params![
                member.agent_instance_id,
                registration.session,
                registration.operation
            ],
        )?;
        opens.push((registration.session, registration.operation));
    }
    Ok(opens)
}

fn edit_node(db: &Connection, member: &Member, patch: TreeNodePatch) -> DbResult<()> {
    if patch.parent_id.is_none()
        && patch.name.is_none()
        && patch.responsibility.is_none()
        && patch.subtree_name.is_none()
    {
        return Err(Fault::invalid("supply at least one member change").into());
    }
    let parent = patch.parent_id.unwrap_or_else(|| member.parent_id.clone());
    let name = patch.name.as_deref().unwrap_or(&member.name);
    let subtree = patch
        .subtree_name
        .unwrap_or_else(|| member.subtree_name.clone());
    if name.trim().is_empty() || subtree.as_deref().is_some_and(|s| s.trim().is_empty()) {
        return Err(Fault::invalid("member and subtree names must not be empty").into());
    }
    db.execute(
        "UPDATE work_nodes SET parent_id=?2,name=?3,responsibility=?4,subtree_name=?5 WHERE id=?1",
        params![
            member.agent_instance_id,
            parent,
            name,
            patch
                .responsibility
                .as_deref()
                .unwrap_or(&member.responsibility),
            subtree
        ],
    )?;
    Ok(())
}

fn retire(db: &Connection, dir: &Path, member: &Member) -> DbResult<()> {
    let changed = db.execute(
        "UPDATE work_nodes SET retired_at=?2 WHERE id=?1 AND retired_at IS NULL",
        params![member.agent_instance_id, now()],
    )?;
    if changed != 0 {
        db.execute(
            "UPDATE works SET result_member_id=NULL WHERE result_member_id=?",
            [&member.agent_instance_id],
        )?;
        entries::cancel_member(db, dir, &member.agent_instance_id, "work member retired")?;
        cancel_open(db, dir, &member.agent_instance_id, "work member retired")?;
    }
    Ok(())
}

pub(crate) fn cancel_open(db: &Connection, dir: &Path, member: &str, reason: &str) -> DbResult<()> {
    let open: Option<(String, String)> = db.query_row(
        "SELECT session_id,open_operation_id FROM work_nodes WHERE id=? AND session_id IS NOT NULL",
        [member],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if let Some((session, operation)) = open
        && sessions::cancel_unclaimed(db, dir, &operation, reason)?
    {
        db.execute(
            "UPDATE sessions SET lifecycle='disconnected' WHERE id=? AND lifecycle='opening'",
            [session],
        )?;
    }
    Ok(())
}

pub(crate) fn cancel_opens(db: &Connection, dir: &Path, work: &str, reason: &str) -> DbResult<()> {
    for member in members(db, work)? {
        cancel_open(db, dir, &member.agent_instance_id, reason)?;
    }
    Ok(())
}

fn input(node: &TreeNodeSpec, agent: String, parent: Option<String>) -> TreeNodeInput {
    TreeNodeInput {
        agent_id: agent,
        parent_id: parent,
        name: node.name.clone(),
        responsibility: node.responsibility.clone(),
        subtree_name: node.subtree_name.clone(),
    }
}

fn install(
    db: &Connection,
    dir: &Path,
    work: &Scope,
    plan: TreePlan,
    replace: bool,
) -> DbResult<BTreeMap<String, String>> {
    let live = members(db, &work.work)?;
    if replace && plan.result_member.is_some() {
        return Err(
            Fault::invalid("resultMemberKey is available only when creating a tree").into(),
        );
    }
    let mut ids = Vec::with_capacity(plan.nodes.len());
    for spec in &plan.nodes {
        match &spec.agent_instance_id {
            Some(member) if replace => {
                checked(&live, member)?;
                ids.push(member.clone());
            }
            Some(_) => {
                return Err(Fault::invalid("a new tree cannot refer to existing members").into());
            }
            None => ids.push(id()),
        }
    }
    let retained = ids.iter().map(String::as_str).collect::<HashSet<_>>();
    for (index, spec) in plan.nodes.iter().enumerate() {
        let parent = plan.parents[index].map(|index| ids[index].clone());
        if let Some(agent) = &spec.agent_id {
            insert_node(db, work, &ids[index], &input(spec, agent.clone(), parent))?;
        } else {
            edit_node(
                db,
                checked(&live, &ids[index])?,
                TreeNodePatch {
                    parent_id: Some(parent),
                    name: spec.name.clone(),
                    responsibility: spec.responsibility.clone(),
                    subtree_name: spec.subtree_name.clone().map(Some),
                },
            )?;
        }
    }
    for member in live
        .iter()
        .filter(|member| !retained.contains(member.agent_instance_id.as_str()))
    {
        retire(db, dir, member)?;
    }
    if let Some(index) = plan.result_member {
        db.execute(
            "UPDATE works SET result_member_id=?2 WHERE id=?1",
            params![work.work, ids[index]],
        )?;
    }
    Ok(plan.nodes.into_iter().map(|n| n.key).zip(ids).collect())
}

fn require_revision(work: &Scope, expected: Option<i64>) -> DbResult<()> {
    if expected.is_some_and(|rev| rev != work.revision) {
        return Err(Fault::new(ErrorKind::PreconditionFailed, "tree revision changed").into());
    }
    Ok(())
}

// These identifiers are part of persisted request digests.
fn journal_operation(change: &TreeChange) -> &'static str {
    match change {
        TreeChange::Install(_) => "agentmux_create_tree",
        TreeChange::Replace(_) => "agentmux_replace_tree",
        TreeChange::Clear => "agentmux_remove_tree",
        TreeChange::Add(_) => "agentmux_add_tree_node",
        TreeChange::Update(..) => "agentmux_update_tree_node",
        TreeChange::Retire(_, true) => "agentmux_remove_subtree",
        TreeChange::Retire(_, false) => "agentmux_remove_tree_node",
    }
}

impl Store {
    pub async fn tree_view(&self, work: String, selector: TreeView) -> Result<Value> {
        self.read(move |db, _| view(db, &scope(db, &work)?, selector))
            .await
    }

    pub async fn write_tree(&self, writ: TreeWrite) -> Result<(Value, Vec<MemberOpen>)> {
        validate_key(&writ.key)?;
        self.write(move |db, dir| {
            let caller = writ.actor.credential_id.as_deref().unwrap_or(&writ.actor.actor);
            let operation = journal_operation(&writ.change);
            let digest = payload::json_digest(&serde_json::to_vec(&(operation, &writ.intent))?);
            let previous: Option<(String, String)> = db.query_row(
                "SELECT digest, response FROM work_tree_writes WHERE work_id=? AND caller=? AND request_key=?",
                params![writ.work, caller, writ.key], |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            if let Some((prior, body)) = previous {
                if prior != digest {
                    return Err(Fault::conflict("request key already used with different tree arguments").into());
                }
                return Ok((payload::get(db, dir, &body)?, Vec::new()));
            }
            let mut work = scope(db, &writ.work)?;
            work.require_active()?;
            work.require_ready()?;
            require_revision(&work, writ.revision)?;
            let live = members(db, &writ.work)?;
            if matches!(&writ.change, TreeChange::Install(_)) != live.is_empty() {
                return Err(Fault::new(ErrorKind::PreconditionFailed, "tree existence changed").into());
            }
            let mut response_view = None;
            let mut key_map = None;
            match writ.change {
                TreeChange::Install(plan) => key_map = Some(install(db, dir, &work, plan, false)?),
                TreeChange::Replace(plan) => key_map = Some(install(db, dir, &work, plan, true)?),
                TreeChange::Clear => {
                    for node in &live { retire(db, dir, node)?; }
                }
                TreeChange::Add(node) => {
                    if let Some(parent) = &node.parent_id { checked(&live, parent)?; }
                    let member = id();
                    insert_node(db, &work, &member, &node)?;
                    response_view = Some(TreeView::Node(member));
                }
                TreeChange::Update(id, patch) => {
                    let node = checked(&live, &id)?;
                    if let Some(Some(parent)) = &patch.parent_id {
                        checked(&live, parent)?;
                        if descendants(&live, &id).contains(parent.as_str()) {
                            return Err(Fault::conflict("cannot move a node below itself or a descendant").into());
                        }
                    }
                    edit_node(db, node, patch)?;
                    response_view = Some(TreeView::Node(id));
                }
                TreeChange::Retire(id, subtree) => {
                    let node = checked(&live, &id)?;
                    if subtree {
                        let branch = descendants(&live, &id);
                        for node in live.iter().filter(|n| branch.contains(n.agent_instance_id.as_str())) {
                            retire(db, dir, node)?;
                        }
                    } else {
                        if live.iter().any(|n| n.parent_id.as_deref() == Some(&id)) {
                            return Err(Fault::conflict("node has children; delete its subtree or move its children").into());
                        }
                        retire(db, dir, node)?;
                    }
                }
            }
            work.revision += 1;
            db.execute("UPDATE works SET tree_revision=?2,updated_at=?3,revision=revision+1 WHERE id=?1", params![work.work, work.revision, now()])?;
            let opens = open_members(db, dir, &work, &writ.actor)?;
            let answer = if let Some(key_map) = key_map {
                json!({"tree":view(db, &work, TreeView::Tree)?,"keyMap":key_map})
            } else if let Some(selector) = response_view {
                view(db, &work, selector)?
            } else {
                json!({"workId":work.work,"treeRevision":work.revision})
            };
            let body = payload::put(db, dir, &answer)?;
            db.execute(
                "INSERT INTO work_tree_writes(work_id,caller,request_key,digest,operation,tree_revision,response,created_at)
                 VALUES(?,?,?,?,?,?,?,?)",
                params![work.work, caller, writ.key, digest, operation, work.revision, body, now()],
            )?;
            Ok((answer, opens))
        }).await
    }
}

fn initial_entry(
    db: &Connection,
    dir: &Path,
    work: &Scope,
    content: Option<Vec<Value>>,
    actor: Identity,
) -> DbResult<()> {
    if let Some(content) = content {
        entries::register(
            db,
            dir,
            entries::EntryRequest {
                work: work.work.clone(),
                key: format!("initial-{}", work.work),
                recipients: None,
                content,
                actor,
            },
        )?;
    }
    Ok(())
}

impl Store {
    pub async fn register_tree_work(
        &self,
        request: WorkTreeRequest,
    ) -> Result<WorkTreeRegistration> {
        validate_key(&request.key)?;
        self.write(move |db, dir| {
            let assignment = request.event_assignment.as_deref();
            let correlation = if let Some(assignment) = assignment {
                let selected = crate::intake::select_work(db, assignment)?;
                if selected.project != request.project {
                    return Err(Fault::invalid("event assignment belongs to a different project").into());
                }
                if let Some(work) = selected.work {
                    return Ok(WorkTreeRegistration {work, fresh:false, opens:Vec::new()});
                }
                Some(selected.key)
            } else {
                None
            };
            let digest = payload::json_digest(&serde_json::to_vec(&request.params)?);
            if let Some(work) = crate::works::existing(db, &request.project, &request.key, &digest)? {
                if let Some(assignment) = assignment { crate::intake::pin_work(db,assignment,&work)?; }
                return Ok(WorkTreeRegistration {work, fresh:false, opens:Vec::new()});
            }
            let ready = request.mode == WorkspaceMode::Existing;
            let body = payload::put(db, dir, &request.params)?;
            db.execute(
                "INSERT INTO works(id,project_id,request_key,input_digest,input_body,input_given,state,
                 workspace_mode,workspace_state,workspace_path,retention_ms,actor,credential_id,created_at,updated_at,correlation_key)
                 VALUES(?1,?2,?3,?4,?5,0,'active',?6,?7,?8,?9,?10,?11,?12,?12,?13)",
                params![request.id, request.project, request.key, digest, body, request.mode.as_str(),
                        if ready { "ready" } else { "reserved" }, request.directory, request.retention_ms,
                        request.actor.actor, request.actor.credential_id, now(),correlation],
            )?;
            if let Some(assignment) = assignment { crate::intake::pin_work(db,assignment,&request.id)?; }
            let mut work = scope(db, &request.id)?;
            if let Some(plan) = request.plan {
                let key_map = install(db, dir, &work, plan, false)?;
                let map = payload::put(db, dir, &json!(key_map))?;
                db.execute("UPDATE works SET tree_revision=1,initial_key_map=?2 WHERE id=?1", params![work.work,map])?;
                work.revision = 1;
            }
            let opens = open_members(db, dir, &work, &request.actor)?;
            if ready {
                initial_entry(db, dir, &work, request.content, request.actor)?;
            }
            Ok(WorkTreeRegistration {work:request.id,fresh:true,opens})
        }).await
    }

    pub async fn bind_tree_work(&self, id: String, owner: Value) -> Result<Vec<MemberOpen>> {
        self.write(move |db, dir| {
            let work = scope(db, &id)?;
            if work.mode != WorkspaceMode::Managed || work.binding != "reserved" {
                return Err(Fault::conflict("workspace is not awaiting provisioning").into());
            }
            let owner = payload::put(db, dir, &owner)?;
            db.execute(
                "UPDATE works SET workspace_state='ready',workspace_owner=?2,updated_at=?3,
                 tree_revision=tree_revision+CASE WHEN state='active' AND tree_revision>0 THEN 1 ELSE 0 END
                 WHERE id=?1",
                params![id,owner,now()],
            )?;
            if !work.active {
                return Ok(Vec::new());
            }
            let (body, actor, credential_id): (String, String, Option<String>) = db.query_row(
                "SELECT input_body,actor,credential_id FROM works WHERE id=?",
                [&id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
            )?;
            let actor = Identity {actor,credential_id};
            let content = serde_json::from_value(payload::get(db, dir, &body)?["content"].take())?;
            let ready = scope(db, &id)?;
            let opens = open_members(db, dir, &ready, &actor)?;
            initial_entry(db, dir, &ready, content, actor)?;
            Ok(opens)
        }).await
    }
}
