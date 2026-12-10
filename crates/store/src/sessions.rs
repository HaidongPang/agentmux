use crate::{
    Store, now,
    observation::{Origin, event},
    payload,
};
pub(crate) use agentmux_core::persistence::{Registration, Session};
use agentmux_core::{Control, Fault, Identity, Launch, Result, id, validate_key};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

fn existing(
    db: &Connection,
    project: &str,
    kind: &str,
    scope: &str,
    key: &str,
    digest: &str,
) -> DbResult<Option<Registration>> {
    let row: Option<(String, String, String)> = db
        .query_row(
            "SELECT id, session_id, input_digest
                 FROM operations WHERE project_id=?
                 AND kind=? AND scope_id=?
                 AND request_key=?",
            params![project, kind, scope, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(operation, session, stored)| {
        if stored != digest {
            return Err(
                Fault::conflict("request key already used with different arguments").into(),
            );
        }
        Ok(Registration {
            operation,
            session,
            fresh: false,
        })
    })
    .transpose()
}
pub(crate) struct RequestKey<'a> {
    pub scope: &'a str,
    pub value: Option<&'a str>,
}

fn register(
    db: &Connection,
    dir: &Path,
    session: &str,
    kind: &str,
    request: RequestKey,
    input: &Value,
    actor: &Identity,
) -> DbResult<Registration> {
    let digest = payload::put(db, dir, input)?;
    let operation = id();
    let n = db.execute(
        "INSERT INTO operations(id, project_id, session_id, kind, scope_id, request_key,
                 input_digest, input_body, status, actor, credential_id, created_at, updated_at)
                 SELECT ?1, project_id, id, ?3, ?4, ?5, ?6, ?6, 'registered', ?7, ?8, ?9, ?9
                 FROM sessions WHERE id=?2",
        params![
            operation,
            session,
            kind,
            request.scope,
            request.value,
            digest,
            actor.actor,
            actor.credential_id,
            now()
        ],
    )?;
    if n == 0 {
        return Err(Fault::missing("session not found").into());
    }
    event(
        db,
        dir,
        session,
        "operation_registered",
        Origin::PLATFORM,
        &json!({"operationId":operation,"kind":kind}),
        Some(&operation),
    )?;
    Ok(Registration {
        operation,
        session: session.to_owned(),
        fresh: true,
    })
}
/// Reserve a platform session and its open operation. The caller owns the
/// idempotency scope, so a Work member never collides with a direct open.
pub(crate) fn open_session(
    db: &Connection,
    dir: &Path,
    launch: &Launch,
    request: RequestKey,
    input: &Value,
    actor: &Identity,
) -> DbResult<Registration> {
    let session = id();
    let config = payload::put(db, dir, &serde_json::to_value(launch)?)?;
    let scope = payload::digest(&serde_json::to_vec(&(
        &launch.project,
        &launch.agent,
        &launch.directory,
        &launch.profile.id,
        &launch.profile.executable,
        &launch.profile.argv,
        &launch.profile.env,
        &launch.profile.secret_refs,
        &launch.profile.auth_method,
        &launch.profile.build_fingerprint,
    ))?);
    db.execute(
        "INSERT INTO sessions(id, project_id, agent_id, profile_id, profile_rev,
         effective_config_body, backend_scope, lifecycle, active_view_gen, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'opening', 1, ?8)",
        params![
            session,
            launch.project,
            launch.agent,
            launch.profile.id,
            launch.revision,
            config,
            scope,
            now()
        ],
    )?;
    db.execute(
        "INSERT INTO view_generations(session_id, gen, sync_mode, state, started_seq)
         SELECT ?1, 1, 'initial', 'active', high_seq
         FROM store_meta",
        [&session],
    )?;
    register(db, dir, &session, "open", request, input, actor)
}
/// Record an input for a session that has not connected yet. It reaches the
/// agent through the normal submission path once the session is active.
pub(crate) fn register_input(
    db: &Connection,
    dir: &Path,
    session: &str,
    key: &str,
    content: &[Value],
    actor: &Identity,
) -> DbResult<Registration> {
    register(
        db,
        dir,
        session,
        "send",
        RequestKey {
            scope: session,
            value: Some(key),
        },
        &json!({"content":content}),
        actor,
    )
}
/// End an operation that no connection has claimed. Claimed work keeps its own outcome.
pub(crate) fn cancel_unclaimed(
    db: &Connection,
    dir: &Path,
    op: &str,
    reason: &str,
) -> DbResult<bool> {
    let body = json!({"reason":reason});
    let key = payload::put(db, dir, &body)?;
    let session: Option<String> = db
        .query_row(
            "UPDATE operations SET status='cancelled_before_send', result_body=?2, updated_at=?3
             WHERE id=?1 AND status='registered' RETURNING session_id",
            params![op, key, now()],
            |r| r.get(0),
        )
        .optional()?;
    let Some(session) = session else {
        return Ok(false);
    };
    event(
        db,
        dir,
        &session,
        "operation_updated",
        Origin::PLATFORM,
        &json!({"operationId":op,"status":"cancelled_before_send","result":body}),
        Some(op),
    )?;
    Ok(true)
}
/// Inputs registered ahead of a session that will not open were never dispatched.
pub(crate) fn cancel_waiting_inputs(
    db: &Connection,
    dir: &Path,
    session: &str,
    reason: &str,
) -> DbResult<()> {
    let mut query = db.prepare(
        "SELECT id FROM operations
         WHERE session_id=? AND kind='send' AND status='registered' ORDER BY rowid",
    )?;
    let waiting = query
        .query_map([session], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(query);
    for op in waiting {
        cancel_unclaimed(db, dir, &op, reason)?;
    }
    Ok(())
}
pub(crate) fn load_session(db: &Connection, dir: &Path, id: &str) -> DbResult<Session> {
    let row: (String, Option<String>, Option<String>, i64, String) = db
        .query_row(
            "SELECT effective_config_body, backend_session_id, connection_id, control_rev,
                 lifecycle FROM sessions
                 WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or_else(|| Fault::missing("session not found"))?;
    Ok(Session {
        id: id.into(),
        launch: serde_json::from_value(payload::get(db, dir, &row.0)?)?,
        backend: row.1,
        connection: row.2,
        control_rev: row.3,
        lifecycle: row.4,
    })
}
pub(crate) fn outcome(db: &Connection, dir: &Path, op: &str) -> DbResult<Value> {
    let (kind, session, status, msg, result): (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
    ) = db
        .query_row(
            "SELECT kind, session_id, status, backend_message_id, result_body
                 FROM operations WHERE id=?",
            [op],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or_else(|| Fault::missing("operation not found"))?;
    let result = result.map(|key| payload::get(db, dir, &key)).transpose()?;
    let mut value = json!({"operationId":op,"sessionId":session,"kind":kind,"status":status,"messageId":msg,"result":result});
    if kind == "send" {
        value["submissionId"] = json!(op);
        let dispatch = db
            .query_row(
                "SELECT d.state, d.stop_reason
                 FROM operations o JOIN compat_history h
                 ON h.session_id=o.session_id
                 AND h.input_key=o.request_key
                 JOIN compat_dispatch d
                 ON d.session_id=h.session_id
                 AND d.input_ordinal=h.ordinal
                 WHERE o.id=?",
                [op],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        if let Some((state, stop)) = dispatch {
            value["execution"] = json!({"state":state,"stopReason":stop});
        }
    }
    Ok(value)
}
pub(crate) fn complete_attempt(
    db: &Connection,
    attempt: &str,
    phase: &str,
    error: Option<&str>,
) -> DbResult<()> {
    db.execute("UPDATE rpc_attempts SET phase=?,finished_at=?,error=? WHERE id=? AND (finished_at IS NULL OR phase='unknown')",
        params![phase,now(),error,attempt])?;
    db.execute(
        "UPDATE interactions SET state='expired' WHERE parent_attempt_id=? AND state='pending'",
        [attempt],
    )?;
    Ok(())
}
pub(crate) fn finish(
    db: &Connection,
    dir: &Path,
    op: &str,
    status: &str,
    body: &Value,
) -> DbResult<()> {
    let key = payload::put(db, dir, body)?;
    let row: Option<String> = db
        .query_row(
            "UPDATE operations SET status=?2, result_body=?3, backend_message_id=?4,
                 updated_at=?5 WHERE id=?1
                 AND status IN ('registered', 'dispatching', 'unknown')
                 RETURNING session_id",
            params![
                op,
                status,
                key,
                body.get("messageId").and_then(Value::as_str),
                now()
            ],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(session) = row {
        event(
            db,
            dir,
            &session,
            "operation_updated",
            Origin::PLATFORM,
            &json!({"operationId":op,"status":status,"result":body}),
            Some(op),
        )?;
    }
    Ok(())
}
fn claim_attempt(
    db: &Connection,
    op: Option<&str>,
    session: &str,
    conn: &str,
    method: &str,
    wire: Option<(String, String)>,
) -> DbResult<String> {
    let valid: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions s WHERE s.id=?1 AND s.connection_id=?2
         AND (?3 IS NULL OR EXISTS(SELECT 1 FROM operations o
         WHERE o.id=?3 AND o.session_id=s.id AND (o.kind <> 'send' OR s.lifecycle='active'))))",
        params![session, conn, op],
        |row| row.get(0),
    )?;
    if !valid {
        return Err(Fault::conflict("stale connection").into());
    }
    if let Some(op) = op
        && db.execute(
            "UPDATE operations SET status='dispatching', updated_at=?
         WHERE id=? AND status='registered'",
            params![now(), op],
        )? != 1
    {
        return Err(Fault::conflict("operation already dispatched").into());
    }
    let attempt = id();
    let (kind, value) = wire.map_or((None, None), |(k, v)| (Some(k), Some(v)));
    db.execute(
        "INSERT INTO rpc_attempts(id, connection_id, operation_id, session_id, method,
         rpc_id_kind, rpc_id_value, phase, started_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'dispatching', ?)",
        params![attempt, conn, op, session, method, kind, value, now()],
    )?;
    Ok(attempt)
}

impl Store {
    pub async fn register_open(
        &self,
        launch: Launch,
        key: String,
        actor: Identity,
    ) -> Result<Registration> {
        validate_key(&key)?;
        self.write(move |db, dir| {
            let input = json!({"projectId":launch.project,"agentId":launch.agent});
            let digest = payload::put(db, dir, &input)?;
            if let Some(r) = existing(db, &launch.project, "open", &launch.project, &key, &digest)?
            {
                return Ok(r);
            }
            open_session(
                db,
                dir,
                &launch,
                RequestKey {
                    scope: &launch.project,
                    value: Some(&key),
                },
                &input,
                &actor,
            )
        })
        .await
    }
    pub async fn previous_submission(
        &self,
        s: String,
        key: String,
        content: Vec<Value>,
    ) -> Result<Option<Value>> {
        self.read(move |db, dir| {
            let project: String = db
                .query_row("SELECT project_id FROM sessions WHERE id=?", [&s], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| Fault::missing("session not found"))?;
            let bytes = serde_json::to_vec(&json!({"content":content}))?;
            let digest = payload::json_digest(&bytes);
            existing(db, &project, "send", &s, &key, &digest)?
                .map(|r| outcome(db, dir, &r.operation))
                .transpose()
        })
        .await
    }
    pub async fn register_send(
        &self,
        session: String,
        key: String,
        content: Vec<Value>,
        actor: Identity,
    ) -> Result<Registration> {
        validate_key(&key)?;
        if content.is_empty() {
            return Err(Fault::invalid("content must contain at least one block"));
        }
        self.write(move |db, dir| {
            let state = load_session(db, dir, &session)?;
            let input = json!({"content":content});
            let digest = payload::put(db, dir, &input)?;
            if let Some(r) = existing(db, &state.launch.project, "send", &session, &key, &digest)? {
                return Ok(r);
            }
            if super::children::child_access(db, dir, &session)?.is_some() {
                return Err(Fault::conflict("send input to the root session").into());
            }
            if state.lifecycle != "active" {
                return Err(Fault::conflict("session is not connected").into());
            }
            let registration = register(
                db,
                dir,
                &session,
                "send",
                RequestKey {
                    scope: &session,
                    value: Some(&key),
                },
                &input,
                &actor,
            )?;
            let legacy: bool = db.query_row(
                "SELECT protocol_version=1 FROM connections WHERE id=?",
                [state.connection],
                |r| r.get(0),
            )?;
            if legacy {
                super::compat::insert(db, dir, &session, &registration.operation, &key, &content)?;
            }
            Ok(registration)
        })
        .await
    }
    pub async fn claim_control(
        &self,
        session: String,
        kind: &'static str,
        guard: Control,
        actor: Identity,
        close_rpc_id: Option<i64>,
    ) -> Result<(String, String)> {
        self.write(move |db, dir| {
            let data = load_session(db, dir, &session)?;
            if let Some((_, _, can_cancel)) = super::children::child_access(db, dir, &session)?
                && (kind != "cancel" || !can_cancel)
            {
                return Err(Fault::conflict("child did not advertise this control").into());
            }
            if data.connection.as_ref() != Some(&guard.connection_id)
                || data.control_rev != guard.control_rev
                || data.lifecycle != "active"
            {
                return Err(Fault::conflict("control target changed; refresh the session").into());
            }
            let reg = register(
                db,
                dir,
                &session,
                kind,
                RequestKey {
                    scope: &session,
                    value: None,
                },
                &serde_json::to_value(&guard)?,
                &actor,
            )?;
            db.execute(
                "UPDATE operations SET expected_conn=?,expected_rev=? WHERE id=?",
                params![guard.connection_id, guard.control_rev, reg.operation],
            )?;
            let method = match (kind, close_rpc_id) {
                ("cancel", None) => "session/cancel",
                ("close", Some(_)) => "session/close",
                ("close", None) => "process/terminate",
                _ => return Err(Fault::invalid("invalid control method").into()),
            };
            let wire = close_rpc_id.map(|id| ("number".to_owned(), id.to_string()));
            let attempt = claim_attempt(
                db,
                Some(&reg.operation),
                &session,
                &guard.connection_id,
                method,
                wire,
            )?;
            db.execute(
                "UPDATE sessions SET control_rev=control_rev+1,
                 lifecycle=CASE WHEN ?1='close' THEN 'closing' ELSE lifecycle END WHERE id=?2",
                params![kind, session],
            )?;
            crate::compat::cancel_queued(db, &session)?;
            Ok((reg.operation, attempt))
        })
        .await
    }
    pub async fn session(&self, id: String) -> Result<Session> {
        self.read(move |db, dir| load_session(db, dir, &id)).await
    }
    pub async fn operation(&self, id: String) -> Result<Value> {
        self.read(move |db, dir| outcome(db, dir, &id)).await
    }
    pub async fn finish(&self, op: String, status: &'static str, result: Value) -> Result<()> {
        self.write(move |db, dir| finish(db, dir, &op, status, &result))
            .await
    }
    pub async fn attach(
        &self,
        session: String,
        conn: String,
        version: u8,
        info: Value,
    ) -> Result<()> {
        self.write(move |db, dir| {
            let s = load_session(db, dir, &session)?;
            if s.backend.is_some() {
                let legacy: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM compat_sessions WHERE session_id=?)",
                    [&session],
                    |row| row.get(0),
                )?;
                if legacy != (version == 1) {
                    return Err(Fault::conflict("agent protocol changed for this session").into());
                }
            }
            db.execute(
                "INSERT INTO connections(id, agent_id, profile_id, profile_rev, peer_impl,
                 protocol_version, capabilities_json, opened_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    conn,
                    s.launch.agent,
                    s.launch.profile.id,
                    s.launch.revision,
                    info.get("info")
                        .or_else(|| info.get("agentInfo"))
                        .unwrap_or(&Value::Null)
                        .to_string(),
                    version,
                    info.get("capabilities")
                        .or_else(|| info.get("agentCapabilities"))
                        .unwrap_or(&Value::Null)
                        .to_string(),
                    now()
                ],
            )?;
            db.execute(
                "UPDATE sessions SET connection_id=?,control_rev=control_rev+1 WHERE id=?",
                params![conn, session],
            )?;
            Ok(())
        })
        .await
    }
    pub async fn activate(
        &self,
        session: String,
        conn: String,
        backend: String,
        version: u8,
        open_operation: Option<(String, String)>,
    ) -> Result<()> {
        self.write(move |db, dir| {
            let n = db.execute(
                "UPDATE sessions SET backend_session_id=coalesce(backend_session_id, ?1),
                 lifecycle='active' WHERE id=?2
                 AND connection_id=?3 AND (backend_session_id IS NULL OR backend_session_id=?1)",
                params![backend, session, conn],
            )?;
            if n != 1 {
                return Err(Fault::conflict("session binding changed").into());
            }
            if version == 1 {
                db.execute(
                    "INSERT OR IGNORE INTO compat_sessions(session_id, v1_backend_scope,
                 v1_session_id, next_ordinal, context_state)
                 SELECT id, backend_scope, ?2, 1, 'active'
                 FROM sessions WHERE id=?1",
                    params![session, backend],
                )?;
            }
            if let Some((op, attempt)) = open_operation {
                complete_attempt(db, &attempt, "replied", None)?;
                finish(
                    db,
                    dir,
                    &op,
                    "accepted",
                    &json!({"sessionId":session,"backendSessionId":backend}),
                )?;
            }
            event(
                db,
                dir,
                &session,
                "session_connected",
                Origin::PLATFORM,
                &json!({"connectionId":conn}),
                None,
            )?;
            if version == 1 {
                // Inputs registered before the protocol was negotiated join the v1 queue in order.
                let mut query = db.prepare(
                    "SELECT id, request_key, input_body FROM operations
                     WHERE session_id=? AND kind='send' AND status='registered'
                     AND request_key IS NOT NULL ORDER BY rowid",
                )?;
                let waiting = query
                    .query_map([&session], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(query);
                for (op, key, body) in waiting {
                    let content: Vec<Value> =
                        serde_json::from_value(payload::get(db, dir, &body)?["content"].take())?;
                    super::compat::insert(db, dir, &session, &op, &key, &content)?;
                }
            }
            Ok(())
        })
        .await
    }
    pub async fn claim(
        &self,
        op: Option<String>,
        session: String,
        conn: String,
        method: String,
        wire: Option<(String, String)>,
    ) -> Result<String> {
        self.write(move |db, _| claim_attempt(db, op.as_deref(), &session, &conn, &method, wire))
            .await
    }
    pub async fn end_attempt(
        &self,
        attempt: String,
        phase: &'static str,
        error: Option<String>,
    ) -> Result<()> {
        self.write(move |db, _| complete_attempt(db, &attempt, phase, error.as_deref()))
            .await
    }
    pub async fn settle_operation(
        &self,
        op: String,
        attempt: String,
        phase: &'static str,
        status: &'static str,
        result: Value,
    ) -> Result<()> {
        self.write(move |db, dir| {
            complete_attempt(db, &attempt, phase, None)?;
            finish(db, dir, &op, status, &result)
        })
        .await
    }
    /// End the selected connections. `exited` states that the daemon observed every
    /// process of those connections exit. Only that evidence releases a Work's workspace.
    pub async fn disconnect(
        &self,
        conn: Option<String>,
        reason: String,
        exited: bool,
    ) -> Result<()> {
        self.write(move |db, dir| {
            let mut q = db.prepare(
                "SELECT s.id, c.id FROM sessions s
                 JOIN connections c ON c.id=s.connection_id
                 WHERE c.ended_at IS NULL
                 AND (?1 IS NULL OR c.id=?1)",
            )?;
            let sessions = q
                .query_map([&conn], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(q);
            for (session, c) in sessions {
                db.execute(
                    "UPDATE interactions SET state=CASE WHEN state='selected' THEN 'unknown' ELSE
                 'expired' END WHERE connection_id=?
                 AND state IN ('pending', 'selected')",
                    [&c],
                )?;
                db.execute(
                    "UPDATE operations SET status='unknown', updated_at=?
                 WHERE session_id=? AND status='dispatching'",
                    params![now(), session],
                )?;
                db.execute(
                    "UPDATE rpc_attempts SET phase='unknown', finished_at=?, error=?
                 WHERE connection_id=?
                 AND finished_at IS NULL",
                    params![now(), reason, c],
                )?;
                db.execute(
                    "UPDATE compat_dispatch
                 SET state='unknown' WHERE session_id=?
                 AND state='dispatching'",
                    [&session],
                )?;
                db.execute(
                    "UPDATE view_generations
                 SET state='abandoned'
                 WHERE session_id=? AND state='building'",
                    [&session],
                )?;
                db.execute(
                    "UPDATE sessions SET connection_id=NULL, control_rev=control_rev+1,
                 lifecycle=CASE WHEN closed_at IS NULL THEN 'disconnected' ELSE 'closed' END
                 WHERE id=? AND connection_id=?",
                    params![session, c],
                )?;
                event(
                    db,
                    dir,
                    &session,
                    "connection_lost",
                    Origin::PLATFORM,
                    &json!({"reason":reason,"connectionId":c}),
                    None,
                )?;
                db.execute(
                    "UPDATE connections SET ended_at=?,end_reason=? WHERE id=?",
                    params![now(), reason, c],
                )?;
                if exited {
                    crate::works::release(db, &session)?;
                }
            }
            Ok(())
        })
        .await
    }
}
