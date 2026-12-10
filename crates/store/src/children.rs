use crate::{Store, now, payload};
use agentmux_core::{Fault, Result, id};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

/// Child identities are introduced by an explicit subagent_update on their
/// parent. A matching title, cwd or wire id from a different scope is insufficient.
pub(crate) fn declare(
    db: &Connection,
    parent: &str,
    connection: &str,
    native: &str,
) -> anyhow::Result<String> {
    let found = db
        .query_row(
            "SELECT child.id, child.parent_id
                 FROM sessions parent JOIN sessions child
                 ON child.agent_id=parent.agent_id
                 AND child.backend_scope=parent.backend_scope
                 WHERE parent.id=? AND child.backend_session_id=?",
            params![parent, native],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    if let Some((child, owner)) = found {
        if owner.as_deref() != Some(parent) {
            return Err(Fault::conflict("child identity already belongs to another parent").into());
        }
        db.execute(
            "UPDATE sessions SET connection_id=?1, control_rev=control_rev+1, lifecycle='active'
                 WHERE id=?2 AND (connection_id IS NULL OR connection_id<>?1)",
            params![connection, child],
        )?;
        return Ok(child);
    }
    let child = id();
    db.execute(
        "INSERT INTO sessions(id, project_id, agent_id, profile_id, profile_rev,
                 effective_config_body, backend_scope, backend_session_id, parent_id,
                 connection_id, lifecycle, active_view_gen, control_rev, created_at)
                 SELECT ?1, project_id, agent_id, profile_id, profile_rev, effective_config_body,
                 backend_scope, ?2, id, ?3, 'active', 1, 1, ?4
                 FROM sessions WHERE id=?5
                 AND connection_id=?3",
        params![child, native, connection, now(), parent],
    )?;
    db.execute(
        "INSERT INTO view_generations(session_id, gen, sync_mode, state, started_seq)
                 SELECT ?, 1, 'initial', 'active', high_seq
                 FROM store_meta",
        [&child],
    )?;
    Ok(child)
}
pub(crate) fn child_access(
    db: &Connection,
    dir: &Path,
    s: &str,
) -> anyhow::Result<Option<(String, String, bool)>> {
    let child = db
        .query_row(
            "SELECT parent_id, backend_session_id
                 FROM sessions WHERE id=?
                 AND parent_id IS NOT NULL",
            [s],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((parent, native)) = child else {
        return Ok(None);
    };
    let record: Option<String> = db
        .query_row(
            "SELECT e.body FROM sessions p
                 JOIN entity_views e ON e.session_id=p.id
                 AND e.gen=p.active_view_gen
                 WHERE p.id=? AND e.kind='child'
                 AND e.entity_key=?",
            params![parent, native],
            |r| r.get(0),
        )
        .optional()?;
    let cancel = if let Some(record) = record {
        payload::get(db, dir, &record)?
            .pointer("/capabilities/cancel")
            .is_some_and(Value::is_object)
    } else {
        false
    };
    let root = db
        .query_row(
            "SELECT owner.id FROM sessions child
                 JOIN sessions owner ON owner.connection_id=child.connection_id
                 WHERE child.id=? AND owner.parent_id IS NULL",
            [s],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or(parent);
    Ok(Some((root, native, cancel)))
}
impl Store {
    pub async fn child_target(&self, s: String) -> Result<Option<(String, String, bool)>> {
        self.read(move |db, dir| child_access(db, dir, &s)).await
    }
    pub async fn bound_session(
        &self,
        connection: String,
        native: String,
    ) -> Result<Option<String>> {
        self.read(move |db, _| {
            Ok(db
                .query_row(
                    "SELECT id FROM sessions WHERE connection_id=? AND backend_session_id=?",
                    params![connection, native],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .await
    }
    pub(crate) fn child_info(db: &Connection, s: &str) -> anyhow::Result<Value> {
        let parent: Option<String> =
            db.query_row("SELECT parent_id FROM sessions WHERE id=?", [s], |r| {
                r.get(0)
            })?;
        Ok(json!(parent))
    }
}
