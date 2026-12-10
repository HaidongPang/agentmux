//! Works and their workspace bindings. A Work keeps its own identity and records
//! the one member session it launches. Filesystem and Git effects run outside this module.
use crate::{
    MemberGrant, Store, collaboration, entries, now, payload, results,
    sessions::{self, RequestKey},
    trees,
};
pub(crate) use agentmux_core::persistence::{CleanupTarget, NewWork, WorkRegistration};
use agentmux_core::{
    ErrorKind, Fault, Identity, Launch, Result, WorkspaceGrant, WorkspaceMode, WorkspacePolicy,
    validate_key,
};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params, types::Value as Column};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(crate) fn existing(
    db: &Connection,
    project: &str,
    key: &str,
    digest: &str,
) -> DbResult<Option<String>> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT id, input_digest FROM works WHERE project_id=? AND request_key=?",
            params![project, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(work, stored)| {
        if stored != digest {
            return Err(
                Fault::conflict("request key already used with different arguments").into(),
            );
        }
        Ok(work)
    })
    .transpose()
}
/// Reserve the member session, its open operation and the initial input in the
/// caller's transaction. The Work keeps a separate identity from all three.
fn register_member(
    db: &Connection,
    dir: &Path,
    work: &str,
    launch: &Launch,
    key: &str,
    content: Option<&[Value]>,
    actor: &Identity,
) -> DbResult<(String, String)> {
    let open = sessions::open_session(
        db,
        dir,
        launch,
        RequestKey {
            scope: work,
            value: Some(key),
        },
        &json!({"projectId":launch.project,"agentId":launch.agent,"workId":work}),
        actor,
    )?;
    let input = content
        .map(|blocks| sessions::register_input(db, dir, &open.session, key, blocks, actor))
        .transpose()?;
    let changed = db.execute(
        "UPDATE works SET session_id=?2, open_operation_id=?3, input_operation_id=?4, updated_at=?5
         WHERE id=?1 AND session_id IS NULL AND state='active'",
        params![
            work,
            open.session,
            open.operation,
            input.as_ref().map(|r| &r.operation),
            now()
        ],
    )?;
    if changed != 1 {
        return Err(Fault::conflict("work cannot accept a member session").into());
    }
    let member: String = db.query_row(
        "UPDATE work_nodes SET session_id=?2,open_operation_id=?3
         WHERE work_id=?1 AND session_id IS NULL AND retired_at IS NULL RETURNING id",
        params![work, open.session, open.operation],
        |row| row.get(0),
    )?;
    if let Some((blocks, submission)) = content.zip(input.as_ref()) {
        entries::link_initial(
            db,
            dir,
            entries::EntryRequest {
                work: work.into(),
                key: format!("initial-{work}"),
                recipients: None,
                content: blocks.to_vec(),
                actor: actor.clone(),
            },
            &member,
            &submission.operation,
        )?;
    }
    Ok((open.session, open.operation))
}
fn author(name: Option<String>, credential: Option<String>) -> Value {
    match name {
        Some(actor) => json!({"actor":actor,"credentialId":credential}),
        None => Value::Null,
    }
}
fn reason(outcome: &Value) -> Value {
    let result = &outcome["result"];
    result
        .get("reason")
        .or_else(|| result.get("message"))
        .filter(|v| v.is_string())
        .cloned()
        .unwrap_or(Value::Null)
}
/// The daemon saw every process of the member's latest launch exit.
pub(crate) fn release(db: &Connection, session: &str) -> DbResult<()> {
    db.execute(
        "UPDATE work_nodes SET backend_released_at=?1
         WHERE session_id=?2 AND backend_started_at IS NOT NULL AND backend_released_at IS NULL",
        params![now(), session],
    )?;
    db.execute(
        "UPDATE works SET backend_released_at=?1, updated_at=?1
         WHERE session_id=?2 AND backend_started_at IS NOT NULL AND backend_released_at IS NULL",
        params![now(), session],
    )?;
    Ok(())
}
pub(crate) fn snapshot(db: &Connection, dir: &Path, id: &str) -> DbResult<Value> {
    let row = db
        .query_row(
            "SELECT w.project_id, w.agent_id, w.state, w.workspace_mode, w.workspace_state,
             w.workspace_path, w.workspace_owner, w.workspace_reason, w.retention_ms, w.session_id,
             w.open_operation_id, w.input_operation_id, w.input_given, w.cleanup_state,
             w.cleanup_reason, w.cleanup_body, w.cleanup_at, w.actor, w.credential_id,
             w.created_at, w.closed_at, w.closed_by, w.closed_credential_id, s.lifecycle
             FROM works w LEFT JOIN sessions s ON s.id=w.session_id WHERE w.id=?",
            [id],
            |r| {
                (0..24)
                    .map(|i| r.get::<_, Column>(i))
                    .collect::<rusqlite::Result<Vec<_>>>()
            },
        )
        .optional()?
        .ok_or_else(|| Fault::missing("work not found"))?;
    let text = |i: usize| match &row[i] {
        Column::Text(v) => Some(v.clone()),
        _ => None,
    };
    let number = |i: usize| match &row[i] {
        Column::Integer(v) => Some(*v),
        _ => None,
    };
    let (state, mode, binding) = (text(2), text(3), text(4));
    let closed = state.as_deref() == Some("closed");
    let managed = mode.as_deref() == Some("managed");
    let ready = binding.as_deref() == Some("ready");
    let owner = text(6).map(|k| payload::get(db, dir, &k)).transpose()?;
    let cleanup = match text(13) {
        Some(disposition) => json!({
            "state": disposition,
            "reason": text(14),
            "checkedAt": number(16),
            "evidence": text(15).map(|k| payload::get(db, dir, &k)).transpose()?,
        }),
        None => Value::Null,
    };
    let workspace = json!({
        "mode": mode,
        "state": binding,
        // The path is published only while the directory is usable.
        "path": ready.then(|| text(5)).flatten(),
        "reservedPath": managed.then(|| text(5)).flatten(),
        "reason": text(7),
        "retentionSeconds": number(8).unwrap_or(0) / 1000,
        "managed": owner.map(|o| json!({
            "provider": o["provider"],
            "root": o["root"],
            "branch": o["branch"],
            "baseCommit": o["baseCommit"],
        })),
        "cleanup": cleanup,
    });
    let open = text(10)
        .map(|op| -> DbResult<Value> {
            let outcome = sessions::outcome(db, dir, &op)?;
            Ok(json!({
                "operationId": op,
                "status": outcome["status"],
                "reason": reason(&outcome),
            }))
        })
        .transpose()?;
    let input = if number(12) != Some(1) {
        Value::Null
    } else if let Some(op) = text(11) {
        let outcome = sessions::outcome(db, dir, &op)?;
        let mut receipt = json!({
            "submissionId": op,
            "status": outcome["status"],
            "messageId": outcome["messageId"],
            "reason": reason(&outcome),
        });
        if let Some(execution) = outcome.get("execution") {
            receipt["execution"] = execution.clone();
        }
        receipt
    } else {
        // No submission exists until the workspace is ready for a member.
        let (status, why) = if closed {
            ("cancelled_before_send", "work closed before dispatch")
        } else if binding.as_deref() == Some("reserved") {
            ("waiting_for_workspace", "the workspace is being prepared")
        } else {
            (
                "cancelled_before_send",
                "the workspace did not become ready",
            )
        };
        json!({"submissionId":null,"status":status,"messageId":null,"reason":why})
    };
    let (tree_revision, result_member, key_map, revision): (
        i64,
        Option<String>,
        Option<String>,
        i64,
    ) = db.query_row(
        "SELECT tree_revision,result_member_id,initial_key_map,revision FROM works WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let initial_entry: Option<String> = db
        .query_row(
            "SELECT id FROM work_entries WHERE work_id=?1 AND request_key='initial-'||?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json!({
        "treeHref":format!("/api/works/{id}/tree"),
        "treeRevision": tree_revision,
        "revision": revision,
        "latestEntryId": results::latest_entry(db,id)?,
        "result": results::snapshot(db,dir,id)?,
        "resultMemberId": result_member,
        "initialEntryId": initial_entry,
        "keyMap": key_map.map(|key| payload::get(db,dir,&key)).transpose()?,
        "workId": id,
        "projectId": text(0),
        "state": state,
        "createdAt": number(19),
        "createdBy": author(text(17), text(18)),
        "closedAt": number(20),
        "closedBy": author(text(21), text(22)),
        "workspace": workspace,
        "member": {
            "agentId": text(1),
            "sessionId": text(9),
            "lifecycle": text(23),
            "open": open,
        },
        "initialInput": input,
    }))
}
/// The root that bounds a Work member's directory. The grant covers exactly the
/// directory recorded with its Work: an existing one inside the project root,
/// or a managed one that is still the checkout this Work provisioned inside
/// the managed root the project grants now.
pub(crate) fn boundary(
    db: &Connection,
    dir: &Path,
    launch: &Launch,
    grant: &WorkspaceGrant,
    root: &str,
    policy: &WorkspacePolicy,
) -> DbResult<PathBuf> {
    let denied = |message: &str| Fault::new(ErrorKind::Forbidden, message);
    type Binding = (String, String, String, Option<String>, Option<String>);
    let row: Option<Binding> = db
        .query_row(
            "SELECT workspace_mode, workspace_state, workspace_path, workspace_owner,
             cleanup_state FROM works WHERE id=? AND project_id=?",
            params![grant.work_id, launch.project],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((mode, state, path, owner, cleanup)) = row else {
        return Err(denied("workspace is not bound to a Work in this project").into());
    };
    if mode != grant.mode.as_str() || Path::new(&path) != launch.directory {
        return Err(denied("session directory is not the Work's workspace").into());
    }
    if grant.mode == WorkspaceMode::Existing {
        return Ok(root.into());
    }
    if matches!(cleanup.as_deref(), Some("removing" | "removed")) {
        return Err(Fault::conflict("managed workspace was reclaimed").into());
    }
    let Some(owner) = owner.filter(|_| state == "ready") else {
        return Err(Fault::conflict("managed workspace is not ready").into());
    };
    let owner = payload::get(db, dir, &owner)?;
    let root = policy
        .managed_root
        .clone()
        .filter(|root| owner["root"].as_str().map(Path::new) == Some(root.as_path()))
        .ok_or_else(|| denied("project no longer grants this managed workspace root"))?;
    let found = fs::metadata(&launch.directory)
        .map_err(|e| Fault::unavailable(format!("managed workspace is unavailable: {e}")))?;
    if owner["device"].as_u64() != Some(found.dev()) || owner["inode"].as_u64() != Some(found.ino())
    {
        return Err(Fault::conflict("managed workspace directory was replaced").into());
    }
    Ok(root)
}

impl Store {
    /// The Work an identical creation already produced. Different arguments
    /// under the same key are a conflict.
    pub async fn existing_work(
        &self,
        project: String,
        key: String,
        params: Value,
    ) -> Result<Option<Value>> {
        validate_key(&key)?;
        self.read(move |db, dir| {
            let digest = payload::json_digest(&serde_json::to_vec(&params)?);
            existing(db, &project, &key, &digest)?
                .map(|work| snapshot(db, dir, &work))
                .transpose()
        })
        .await
    }
    /// Record a Work and its workspace before anything is dispatched. An
    /// existing directory is already verified, so its member session, open
    /// operation and initial input are registered in the same transaction.
    /// A managed directory is only reserved here.
    pub async fn register_work(&self, new: NewWork) -> Result<WorkRegistration> {
        validate_key(&new.key)?;
        if new.content.as_ref().is_some_and(Vec::is_empty) {
            return Err(Fault::invalid("content must contain at least one block"));
        }
        let mode = new
            .launch
            .workspace
            .as_ref()
            .filter(|grant| grant.work_id == new.id)
            .map(|grant| grant.mode)
            .ok_or_else(|| Fault::internal("work launch does not name its workspace"))?;
        let path = new
            .launch
            .directory
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| Fault::invalid("workspace path must be valid UTF-8"))?;
        self.write(move |db, dir| {
            let digest = payload::put(db, dir, &new.params)?;
            if let Some(work) = existing(db, &new.launch.project, &new.key, &digest)? {
                return Ok(WorkRegistration {
                    work,
                    fresh: false,
                    member: None,
                });
            }
            let ready = mode == WorkspaceMode::Existing;
            db.execute(
                "INSERT INTO works(id, project_id, agent_id, request_key, input_digest, input_body,
                 input_given, state, workspace_mode, workspace_state, workspace_path, retention_ms,
                 actor, credential_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, 'active', ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                params![
                    new.id,
                    new.launch.project,
                    new.launch.agent,
                    new.key,
                    digest,
                    new.content.is_some(),
                    mode.as_str(),
                    if ready { "ready" } else { "reserved" },
                    path,
                    new.retention_ms,
                    new.actor.actor,
                    new.actor.credential_id,
                    now()
                ],
            )?;
            trees::seed_single(db, &new.id, &new.launch.agent)?;
            let member = if ready {
                Some(register_member(
                    db,
                    dir,
                    &new.id,
                    &new.launch,
                    &new.key,
                    new.content.as_deref(),
                    &new.actor,
                )?)
            } else {
                None
            };
            Ok(WorkRegistration {
                work: new.id,
                fresh: true,
                member,
            })
        })
        .await
    }
    /// Attach the ownership record of a provisioned managed directory and, while
    /// the Work is still open, register its member exactly once.
    pub async fn bind_work(
        &self,
        work: String,
        launch: Launch,
        owner: Value,
    ) -> Result<Option<(String, String)>> {
        self.write(move |db, dir| {
            type Reserved = (
                String,
                String,
                String,
                String,
                String,
                Option<String>,
                String,
            );
            let row: Option<Reserved> = db
                .query_row(
                    "SELECT state, workspace_state, workspace_path, request_key, actor,
                     credential_id, input_body FROM works WHERE id=? AND workspace_mode='managed'",
                    [&work],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()?;
            let Some((state, binding, path, key, actor, credential_id, input)) = row else {
                return Err(Fault::missing("work not found").into());
            };
            if binding != "reserved" {
                return Err(Fault::conflict("workspace is not awaiting provisioning").into());
            }
            if Path::new(&path) != launch.directory {
                return Err(
                    Fault::conflict("provisioned directory differs from its reservation").into(),
                );
            }
            let record = payload::put(db, dir, &owner)?;
            db.execute(
                "UPDATE works SET workspace_state='ready', workspace_owner=?2, updated_at=?3,
                     tree_revision=tree_revision+CASE WHEN state='active' THEN 1 ELSE 0 END
                 WHERE id=?1",
                params![work, record, now()],
            )?;
            if state != "active" {
                return Ok(None);
            }
            let content: Option<Vec<Value>> =
                serde_json::from_value(payload::get(db, dir, &input)?["content"].take())?;
            let actor = Identity {
                actor,
                credential_id,
            };
            Ok(Some(register_member(
                db,
                dir,
                &work,
                &launch,
                &key,
                content.as_deref(),
                &actor,
            )?))
        })
        .await
    }
    /// Report a reservation that did not become a usable directory. No member is launched.
    pub async fn fail_workspace(
        &self,
        work: String,
        state: &'static str,
        reason: String,
    ) -> Result<()> {
        self.write(move |db, _| {
            db.execute(
                "UPDATE works SET workspace_state=?2, workspace_reason=?3, updated_at=?4
                 WHERE id=?1 AND workspace_state='reserved'",
                params![work, state, reason, now()],
            )?;
            Ok(())
        })
        .await
    }
    /// Record that a backend process is about to start in a Work member's
    /// workspace. This commits before the process exists, so a daemon that dies
    /// at any later point leaves the use on record. A launch that follows one
    /// whose exit was never observed marks the Work for good: a later observed
    /// exit says nothing about the earlier process. Other sessions record nothing.
    pub async fn launching(&self, session: String) -> Result<()> {
        self.write(move |db, _| {
            db.execute(
                "UPDATE works SET backend_unproven_at=CASE
                 WHEN backend_started_at IS NOT NULL AND backend_released_at IS NULL
                 THEN coalesce(backend_unproven_at, ?1) ELSE backend_unproven_at END,
                 backend_started_at=?1, backend_released_at=NULL, updated_at=?1
                 WHERE session_id=?2",
                params![now(), session],
            )?;
            db.execute(
                "UPDATE work_nodes SET backend_unproven_at=CASE
                 WHEN backend_started_at IS NOT NULL AND backend_released_at IS NULL
                 THEN coalesce(backend_unproven_at,?1) ELSE backend_unproven_at END,
                 backend_started_at=?1,backend_released_at=NULL WHERE session_id=?2",
                params![now(), session],
            )?;
            Ok(())
        })
        .await
    }
    /// Record that every process of the member's latest launch was seen to exit.
    pub async fn released(&self, session: String) -> Result<()> {
        self.write(move |db, _| release(db, &session)).await
    }
    pub async fn project_works(&self, project: String, after: Option<i64>) -> Result<Value> {
        if after.is_some_and(|after| after < 0) {
            return Err(Fault::invalid("work cursor must not be negative"));
        }
        self.read(move |db, dir| {
            let mut cursor = after.unwrap_or(0);
            let mut query = db.prepare("SELECT rowid,id FROM works WHERE project_id=? AND rowid>? ORDER BY rowid LIMIT 100")?;
            let mut works = Vec::new();
            for row in query.query_map(params![project,cursor], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))? {
                let (row,id) = row?;
                works.push(snapshot(db,dir,&id)?);
                cursor = row;
            }
            Ok(json!({"works":works,"nextAfter":cursor}))
        }).await
    }
    pub async fn work(&self, id: String) -> Result<Value> {
        self.read(move |db, dir| snapshot(db, dir, &id)).await
    }
    /// End intake for a Work. Deliveries no agent has claimed end with it, while
    /// claimed operations, sessions and approvals keep their own evidence.
    /// Repeating the close returns the original closure.
    pub async fn close_work(&self, work: String, actor: Identity) -> Result<Value> {
        self.close_work_as(work, actor, None).await
    }

    pub async fn close_work_as(
        &self,
        work: String,
        actor: Identity,
        member: Option<MemberGrant>,
    ) -> Result<Value> {
        self.write(move |db, dir| {
            collaboration::authorize_result(db, member.as_ref(), &work)?;
            let actor = member.as_ref().map(MemberGrant::identity).unwrap_or(actor);
            type Open = (
                String,
                String,
                Option<String>,
                Option<String>,
                Option<String>,
            );
            let row: Option<Open> = db
                .query_row(
                    "SELECT state, workspace_mode, session_id, open_operation_id,
                     input_operation_id FROM works WHERE id=?",
                    [&work],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((state, mode, session, open, input)) = row else {
                return Err(Fault::missing("work not found").into());
            };
            if state == "active" {
                // A user-owned directory is settled at once. A managed one waits for its checks.
                let (cleanup, why) = if mode == "managed" {
                    ("pending", "awaiting_release")
                } else {
                    ("retained", "user_owned")
                };
                db.execute(
                    "UPDATE works SET state='closed', closed_at=?2, closed_by=?3,
                     closed_credential_id=?4, cleanup_state=?5, cleanup_reason=?6, cleanup_at=?2,
                     updated_at=?2, revision=revision+1 WHERE id=?1",
                    params![work, now(), actor.actor, actor.credential_id, cleanup, why],
                )?;
                let closed = "work closed before dispatch";
                entries::cancel_work(db, dir, &work, closed)?;
                trees::cancel_opens(db, dir, &work, closed)?;
                if let Some(op) = &input {
                    entries::cancel_operation(db, dir, op, closed)?;
                }
                if let Some(op) = &open
                    && sessions::cancel_unclaimed(db, dir, op, closed)?
                {
                    db.execute(
                        "UPDATE sessions SET lifecycle='disconnected'
                         WHERE id=? AND lifecycle='opening'",
                        [&session],
                    )?;
                }
            }
            snapshot(db, dir, &work)
        })
        .await
    }
    /// A closed managed Work whose directory is not settled yet.
    pub async fn cleanup_target(&self, work: String) -> Result<Option<CleanupTarget>> {
        self.read(move |db, dir| {
            let row = db
                .query_row(
                    "SELECT project_id, workspace_path, workspace_state, workspace_owner,
                     session_id, backend_unproven_at IS NULL
                     AND (backend_started_at IS NULL OR backend_released_at IS NOT NULL)
                     AND NOT EXISTS (SELECT 1 FROM work_nodes n WHERE n.work_id=works.id
                       AND (n.backend_unproven_at IS NOT NULL OR
                            (n.backend_started_at IS NOT NULL AND n.backend_released_at IS NULL))),
                     closed_at + retention_ms, cleanup_state, cleanup_reason FROM works
                     WHERE id=? AND state='closed' AND workspace_mode='managed'
                     AND cleanup_state IN ('pending','removing','blocked')",
                    [&work],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, bool>(5)?,
                            r.get::<_, i64>(6)?,
                            r.get::<_, String>(7)?,
                            r.get::<_, Option<String>>(8)?,
                        ))
                    },
                )
                .optional()?;
            let Some((
                project,
                path,
                workspace_state,
                owner,
                session,
                exit_observed,
                due_at,
                state,
                reason,
            )) = row
            else {
                return Ok(None);
            };
            let mut members = db.prepare(
                "SELECT session_id FROM work_nodes WHERE work_id=? AND session_id IS NOT NULL ORDER BY session_id",
            )?;
            let sessions = members.query_map([&work], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            // Child sessions share the member's process, so any bound descendant keeps it in use.
            let in_use: bool = db.query_row(
                "WITH RECURSIVE tree(id) AS (SELECT session_id FROM work_nodes WHERE work_id=?1 UNION
                 SELECT s.id FROM sessions s JOIN tree t ON s.parent_id=t.id)
                 SELECT EXISTS(SELECT 1 FROM sessions s JOIN tree t ON t.id=s.id
                 WHERE s.connection_id IS NOT NULL)",
                [&work],
                |r| r.get(0),
            )?;
            Ok(Some(CleanupTarget {
                project,
                path: path.into(),
                workspace_state,
                owner: owner.map(|k| payload::get(db, dir, &k)).transpose()?,
                session,
                sessions,
                in_use,
                exit_observed,
                due_at,
                state,
                reason,
            }))
        })
        .await
    }
    /// Closed managed Works whose retention has elapsed and whose directory is not settled.
    pub async fn cleanup_due(&self) -> Result<Vec<String>> {
        self.read(move |db, _| {
            let mut query = db.prepare(
                "SELECT id FROM works WHERE state='closed' AND workspace_mode='managed'
                 AND cleanup_state IN ('pending','removing') AND closed_at + retention_ms <= ?
                 ORDER BY closed_at, id",
            )?;
            Ok(query
                .query_map([now()], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
    /// Keep the latest cleanup decision and the evidence it rested on. Returns
    /// false when the Work no longer awaits a decision.
    pub async fn record_cleanup(
        &self,
        work: String,
        state: &'static str,
        reason: String,
        evidence: Value,
    ) -> Result<bool> {
        self.write(move |db, dir| {
            let body = payload::put(db, dir, &evidence)?;
            let changed = db.execute(
                "UPDATE works SET cleanup_state=?2, cleanup_reason=?3, cleanup_body=?4,
                 cleanup_at=?5, updated_at=?5, workspace_state=CASE WHEN ?2='removed'
                 THEN 'removed' ELSE workspace_state END
                 WHERE id=?1 AND state='closed' AND workspace_mode='managed'
                 AND cleanup_state IN ('pending','removing','blocked')",
                params![work, state, reason, body, now()],
            )?;
            Ok(changed == 1)
        })
        .await
    }
    /// Settle what a restart left undecided. Provisioning ran outside this
    /// record, so an interrupted reservation is reported instead of repeated.
    pub async fn recover_works(&self) -> Result<()> {
        self.write(move |db, dir| {
            db.execute(
                "UPDATE works SET workspace_state='unknown', updated_at=?,
                 workspace_reason='provisioning was interrupted by a daemon restart'
                 WHERE workspace_state='reserved'",
                [now()],
            )?;
            let mut query = db.prepare(
                "SELECT w.session_id FROM works w
                 JOIN operations o ON o.id=w.open_operation_id
                 JOIN operations i ON i.id=w.input_operation_id
                 WHERE i.status='registered'
                 AND o.status IN ('rejected','unknown','cancelled_before_send')",
            )?;
            let stranded = query
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(query);
            for session in stranded {
                sessions::cancel_waiting_inputs(db, dir, &session, "member session did not open")?;
            }
            Ok(())
        })
        .await
    }
}
