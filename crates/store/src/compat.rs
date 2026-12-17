use crate::{
    Store, now,
    observation::{Origin, event},
    payload,
    sessions::finish,
};
pub(crate) use agentmux_core::persistence::Queued;
use agentmux_core::{Fault, Result, id};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

/// Insert the canonical message and its dispatch record inside the submission transaction.
pub(crate) fn insert(
    db: &rusqlite::Connection,
    dir: &std::path::Path,
    s: &str,
    op: &str,
    key: &str,
    content: &[Value],
) -> anyhow::Result<()> {
    let ordinal: i64 = db.query_row(
        "UPDATE compat_sessions
                 SET next_ordinal = next_ordinal + 1
                 WHERE session_id = ? RETURNING next_ordinal - 1",
        [s],
        |row| row.get(0),
    )?;
    let message = id();
    let body = payload::put(db, dir, &json!(content))?;
    db.execute(
        "INSERT INTO compat_history VALUES (?,?,'user_message',?,?,?,?,?)",
        params![s, ordinal, message, key, body, body, now()],
    )?;
    db.execute(
        "INSERT INTO compat_dispatch(session_id, input_ordinal, state)
                 VALUES (?, ?, 'queued')",
        params![s, ordinal],
    )?;
    let generation: i64 = db.query_row(
        "SELECT active_view_gen FROM sessions WHERE id = ?",
        [s],
        |r| r.get(0),
    )?;
    let update = json!({"sessionUpdate":"user_message","messageId":message,"content":content,"viewGeneration":generation});
    let seq = event(
        db,
        dir,
        s,
        "user_message",
        Origin::LEGACY,
        &update,
        Some(op),
    )?;
    let view = payload::put(db, dir, &update)?;
    db.execute(
        "INSERT INTO entity_views VALUES (?,?,'message',?,?,?,?)",
        params![s, generation, message, view, seq, now()],
    )?;
    finish(db, dir, op, "accepted", &json!({"messageId":message}))
}
impl Store {
    pub async fn take_legacy(
        &self,
        s: String,
        conn: String,
        number: String,
    ) -> Result<Option<Queued>> {
        self.write(move |db, dir| {
            let row: Option<(i64, String, String, String)> = db
                .query_row(
                    "SELECT d.input_ordinal, h.entity_id, h.body, d.state
                 FROM compat_dispatch d
                 JOIN compat_history h
                 ON h.session_id=d.session_id
                 AND h.ordinal=d.input_ordinal
                 JOIN sessions s ON s.id=d.session_id
                 WHERE d.session_id=? AND s.connection_id=?
                 AND s.lifecycle='active'
                 AND d.state IN ('queued', 'dispatching', 'unknown')
                 ORDER BY d.input_ordinal LIMIT 1",
                    params![s, conn],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((ordinal, message_id, body, state)) = row else {
                return Ok(None);
            };
            if state != "queued" {
                return Ok(None);
            }
            let attempt = id();
            db.execute(
                "INSERT INTO rpc_attempts(id, connection_id, session_id, method, rpc_id_kind,
                 rpc_id_value, phase, started_at)
                 VALUES (?, ?, ?, 'session/prompt', 'number', ?, 'dispatching', ?)",
                params![attempt, conn, s, number, now()],
            )?;
            db.execute(
                "UPDATE compat_dispatch
                 SET state='dispatching', attempt_id=?, started_at=?
                 WHERE session_id=? AND input_ordinal=?",
                params![attempt, now(), s, ordinal],
            )?;
            Ok(Some(Queued {
                ordinal,
                message_id,
                content: serde_json::from_value(payload::get(db, dir, &body)?)?,
            }))
        })
        .await
    }
    pub async fn settled_legacy(
        &self,
        s: String,
        ordinal: i64,
        reason: Option<String>,
    ) -> Result<()> {
        self.write(move |db, dir| {
            let state = if reason.is_some() {
                "finished"
            } else {
                "unknown"
            };
            let attempt: Option<String> = db
                .query_row(
                    "UPDATE compat_dispatch
                 SET state=?1, ended_at=?2, stop_reason=?3
                 WHERE session_id=?4 AND input_ordinal=?5
                 AND state IN ('dispatching', 'unknown')
                 RETURNING attempt_id",
                    params![state, now(), reason, s, ordinal],
                    |r| r.get(0),
                )
                .optional()?;
            let attempt = attempt.ok_or_else(|| Fault::conflict("v1 queue head changed"))?;
            db.execute(
                "UPDATE rpc_attempts SET phase=?,finished_at=? WHERE id=?",
                params![state, now(), attempt],
            )?;
            event(
                db,
                dir,
                &s,
                "compat_dispatch",
                Origin::LEGACY,
                &json!({"ordinal":ordinal,"state":state,"stopReason":reason}),
                None,
            )?;
            Ok(())
        })
        .await
    }
}
pub(crate) fn cancel_queued(db: &rusqlite::Connection, session: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE compat_dispatch SET state='cancelled', ended_at=?, stop_reason='cancelled'
         WHERE session_id=? AND state='queued'",
        params![now(), session],
    )?;
    Ok(())
}
