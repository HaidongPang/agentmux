use crate::{
    Store, now,
    observation::{Origin, event},
    payload,
};
use agentmux_core::{Fault, Identity, Result, id};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn list(
    db: &Connection,
    dir: &Path,
    project: Option<&str>,
    session: Option<&str>,
) -> DbResult<Value> {
    let mut q = db.prepare(
        "SELECT id, project_id, session_id, kind, question_body
                 FROM interactions WHERE state='pending'
                 AND (?1 IS NULL OR project_id=?1)
                 AND (?2 IS NULL OR session_id=?2)
                 ORDER BY rowid",
    )?;
    let mut rows = q.query(params![project, session])?;
    let mut result = vec![];
    while let Some(r) = rows.next()? {
        result.push(json!({
            "interactionId": r.get::<_, String>(0)?,
            "projectId": r.get::<_, String>(1)?,
            "sessionId": r.get::<_, Option<String>>(2)?,
            "kind": r.get::<_, String>(3)?,
            "question": payload::get(db, dir, &r.get::<_, String>(4)?)?,
        }));
    }
    Ok(json!(result))
}
impl Store {
    pub async fn interactions(&self, p: String) -> Result<Value> {
        self.read(move |db, dir| Ok(json!({"interactions":list(db,dir,Some(&p),None)?})))
            .await
    }
    pub async fn ask(
        &self,
        s: String,
        c: String,
        wire: (String, String),
        kind: String,
        question: Value,
    ) -> Result<String> {
        self.write(move |db, dir| {
            let i = id();
            let body = payload::put(db, dir, &question)?;
            let parent = if question.get("sessionId").and_then(Value::as_str).is_none() {
                let req = question
                    .get("requestId")
                    .ok_or_else(|| Fault::invalid("request-scoped interaction has no requestId"))?;
                let (ty, key) = if let Some(x) = req.as_str() {
                    ("string", x.to_owned())
                } else {
                    ("number", req.to_string())
                };
                Some(
                    db.query_row(
                        "SELECT id FROM rpc_attempts
                 WHERE connection_id=?
                 AND rpc_id_kind=? AND rpc_id_value=?
                 AND finished_at IS NULL",
                        params![c, ty, key],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                    .ok_or_else(|| Fault::conflict("parent request expired"))?,
                )
            } else {
                None
            };
            let attached = if parent.is_none() {
                Some(s.as_str())
            } else {
                None
            };
            let n = db.execute(
                "INSERT INTO interactions(id, project_id, connection_id, inbound_id_kind,
                 inbound_id_value, kind, session_id, parent_attempt_id, question_body, state)
                 SELECT ?1, project_id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending'
                 FROM sessions WHERE id=?9
                 AND connection_id=?2",
                params![i, c, wire.0, wire.1, kind, attached, parent, body, s],
            )?;
            if n != 1 {
                return Err(Fault::conflict("connection is no longer active").into());
            }
            if attached.is_some() {
                event(
                    db,
                    dir,
                    &s,
                    "interaction_pending",
                    Origin::PLATFORM,
                    &json!({"interactionId":i}),
                    None,
                )?;
            }
            Ok(i)
        })
        .await
    }
    pub async fn select_answer(&self, i: String, answer: Value, actor: Identity) -> Result<()> {
        self.write(move |db, dir| {
            let key = payload::put(db, dir, &answer)?;
            let s: Option<Option<String>> = db
                .query_row(
                    "UPDATE interactions SET state='selected', answer_body=?2, selected_by=?3,
                 credential_id=?4, selected_at=?5
                 WHERE id=?1 AND state='pending'
                 RETURNING session_id",
                    params![i, key, actor.actor, actor.credential_id, now()],
                    |r| r.get(0),
                )
                .optional()?;
            match s {
                None => return Err(Fault::conflict("interaction is no longer pending").into()),
                Some(Some(s)) => {
                    event(
                        db,
                        dir,
                        &s,
                        "interaction_selected",
                        Origin::PLATFORM,
                        &json!({"interactionId":i}),
                        None,
                    )?;
                }
                _ => {}
            }
            Ok(())
        })
        .await
    }
    pub async fn settle_answer(&self, i: String, written: bool) -> Result<()> {
        self.write(move |db, dir| {
            let status = if written { "written" } else { "unknown" };
            let changed: Option<(Option<String>, String)> = db.query_row(
                "UPDATE interactions SET state=CASE WHEN state='withdrawn' THEN state ELSE ?2 END,
                 written_at=?3 WHERE id=?1 AND (state IN ('selected','withdrawn') OR (state='unknown' AND ?4))
                 RETURNING session_id, state",
                params![i, status, written.then(now), written],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            if let Some((Some(session), state)) = changed {
                event(db, dir, &session, "interaction_result", Origin::PLATFORM,
                    &json!({"interactionId":i,"state":state,"responseWritten":written}), None)?;
            }
            Ok(())
        }).await
    }
    pub async fn withdraw(&self, c: String, wire: (String, String)) -> Result<Option<String>> {
        self.write(move |db, dir| {
            let row: Option<(String, Option<String>)> = db
                .query_row(
                    "UPDATE interactions SET state='withdrawn'
                 WHERE connection_id=?
                 AND inbound_id_kind=?
                 AND inbound_id_value=?
                 AND state='pending' RETURNING id, session_id",
                    params![c, wire.0, wire.1],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((ref i, Some(ref s))) = row {
                event(
                    db,
                    dir,
                    s,
                    "interaction_withdrawn",
                    Origin::PLATFORM,
                    &json!({"interactionId":i}),
                    None,
                )?;
            }
            Ok(row.map(|v| v.0))
        })
        .await
    }
}
