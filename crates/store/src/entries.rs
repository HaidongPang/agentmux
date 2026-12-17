//! Durable Work input and its per-member session submissions.
use crate::{Store, compat, now, payload, sessions, trees};
pub(crate) use agentmux_core::persistence::{Dispatch, EntryRegistration, EntryRequest};
use agentmux_core::{Fault, Result, id, validate_key};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

fn save(db: &Connection, dir: &Path, request: &EntryRequest, digest: &str) -> DbResult<String> {
    let entry = id();
    let content = payload::put(db, dir, &json!(request.content))?;
    db.execute(
        "INSERT INTO work_entries(id,work_id,request_key,digest,content,actor,credential_id,created_at)
         VALUES(?,?,?,?,?,?,?,?)",
        params![entry, request.work, request.key, digest, content, request.actor.actor, request.actor.credential_id, now()],
    )?;
    db.execute(
        "UPDATE works SET revision=revision+1,updated_at=?2 WHERE id=?1",
        params![request.work, now()],
    )?;
    Ok(entry)
}

pub(crate) fn view(db: &Connection, dir: &Path, work: &str, entry: &str) -> DbResult<Value> {
    let (key, body, actor, credential, timestamp): (String, String, String, Option<String>, i64) = db
        .query_row(
            "SELECT request_key,content,actor,credential_id,created_at FROM work_entries WHERE work_id=? AND id=?",
            params![work, entry], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional()?.ok_or_else(|| Fault::missing("entry not found in this Work"))?;
    let mut query = db.prepare(
        "SELECT d.member_id,d.operation_id,o.session_id FROM work_deliveries d
         JOIN operations o ON o.id=d.operation_id WHERE d.work_id=? AND d.entry_id=? ORDER BY d.member_id",
    )?;
    let mut deliveries = Vec::new();
    for destination in query.query_map(params![work, entry], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (member, operation, session) = destination?;
        let outcome = sessions::outcome(db, dir, &operation)?;
        deliveries.push(json!({
            "agentInstanceId":member,"sessionId":session,"submissionId":operation,
            "status":outcome["status"],"messageId":outcome["messageId"],
            "execution":outcome["execution"],"result":outcome["result"]
        }));
    }
    Ok(json!({
        "workId":work,"entryId":entry,"requestKey":key,"content":payload::get(db, dir, &body)?,
        "createdAt":timestamp,"createdBy":{"actor":actor,"credentialId":credential},"deliveries":deliveries,
    }))
}

pub(crate) fn register(
    db: &Connection,
    dir: &Path,
    request: EntryRequest,
) -> DbResult<EntryRegistration> {
    validate_key(&request.key)?;
    if request.content.is_empty() {
        return Err(Fault::invalid("content must contain at least one block").into());
    }
    let mut recipients = request.recipients.clone();
    if let Some(ids) = &mut recipients {
        if ids.is_empty() {
            return Err(Fault::invalid("explicit recipients cannot be empty").into());
        }
        ids.sort_unstable();
        if ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Fault::invalid("recipients must be distinct").into());
        }
    }
    let digest = payload::json_digest(&serde_json::to_vec(&(&recipients, &request.content))?);
    let previous: Option<(String, String)> = db
        .query_row(
            "SELECT id,digest FROM work_entries WHERE work_id=? AND request_key=?",
            params![request.work, request.key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((entry, prior)) = previous {
        if digest != prior {
            return Err(Fault::conflict(
                "request key already used with different input or recipients",
            )
            .into());
        }
        return Ok(EntryRegistration {
            receipt: view(db, dir, &request.work, &entry)?,
            dispatch: Vec::new(),
        });
    }
    let work = trees::scope(db, &request.work)?;
    work.require_active()?;
    work.require_ready()?;
    let mut query = db.prepare(
        "SELECT n.id,n.parent_id,s.id,s.lifecycle,c.protocol_version,c.capabilities_json
         FROM work_nodes n LEFT JOIN sessions s ON s.id=n.session_id
         LEFT JOIN connections c ON c.id=s.connection_id
         WHERE n.work_id=? AND n.retired_at IS NULL ORDER BY n.rowid",
    )?;
    let mut targets = Vec::new();
    let mut selected = recipients
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect::<BTreeSet<_>>());
    let mut rows = query.query([&request.work])?;
    while let Some(row) = rows.next()? {
        let node: String = row.get(0)?;
        let parent: Option<String> = row.get(1)?;
        let target = selected
            .as_mut()
            .map_or(parent.is_none(), |ids| ids.remove(node.as_str()));
        if target {
            targets.push((
                node,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<u8>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ));
        }
    }
    if targets.is_empty() || selected.is_some_and(|ids| !ids.is_empty()) {
        return Err(Fault::invalid("every recipient must be a live member of this Work").into());
    }
    let entry = save(db, dir, &request, &digest)?;
    // The generated operation key also avoids collisions with direct session submissions.
    let key = format!("work-entry-{entry}");
    let mut dispatch = Vec::new();
    for (member, session, lifecycle, version, capabilities) in targets {
        let session = session.ok_or_else(|| Fault::conflict("member has no session"))?;
        let registration =
            sessions::register_input(db, dir, &session, &key, &request.content, &request.actor)?;
        db.execute(
            "INSERT INTO work_deliveries VALUES(?,?,?,?)",
            params![request.work, entry, member, registration.operation],
        )?;
        if matches!(lifecycle.as_deref(), Some("closed" | "closing")) {
            sessions::finish(
                db,
                dir,
                &registration.operation,
                "rejected",
                &json!({"reason":"member session is closed"}),
            )?;
            continue;
        }
        if lifecycle.as_deref() == Some("active")
            && let Some(version) = version
        {
            let capabilities: Value =
                serde_json::from_str(capabilities.as_deref().unwrap_or("{}"))?;
            let prompt = if version == 1 {
                &capabilities["promptCapabilities"]
            } else {
                &capabilities["session"]["prompt"]
            };
            if let Some(reason) = unsupported(prompt, &request.content) {
                sessions::finish(
                    db,
                    dir,
                    &registration.operation,
                    "rejected",
                    &json!({"reason":reason}),
                )?;
                continue;
            }
            if version == 1 {
                compat::insert(
                    db,
                    dir,
                    &session,
                    &registration.operation,
                    &key,
                    &request.content,
                )?;
            }
        }
        dispatch.push(Dispatch {
            session,
            operation: registration.operation,
            key: key.clone(),
        });
    }
    Ok(EntryRegistration {
        receipt: view(db, dir, &request.work, &entry)?,
        dispatch,
    })
}

pub(crate) fn unsupported(prompt: &Value, content: &[Value]) -> Option<String> {
    content
        .iter()
        .filter_map(|block| match block["type"].as_str() {
            Some("image") => Some("image"),
            Some("audio") => Some("audio"),
            Some("resource") => Some("embeddedContext"),
            _ => None,
        })
        .find(|cap| {
            prompt
                .get(cap)
                .is_none_or(|v| !(v.is_object() || v == true))
        })
        .map(|cap| format!("agent does not support {cap} inputs"))
}

pub(crate) fn link_initial(
    db: &Connection,
    dir: &Path,
    request: EntryRequest,
    member: &str,
    operation: &str,
) -> DbResult<()> {
    let digest = payload::json_digest(&serde_json::to_vec(&(
        &request.recipients,
        &request.content,
    ))?);
    let entry = save(db, dir, &request, &digest)?;
    db.execute(
        "INSERT INTO work_deliveries VALUES(?,?,?,?)",
        params![request.work, entry, member, operation],
    )?;
    Ok(())
}

pub(crate) fn cancel_operation(
    db: &Connection,
    dir: &Path,
    operation: &str,
    reason: &str,
) -> DbResult<()> {
    let registered: bool = db.query_row(
        "SELECT status='registered' FROM operations WHERE id=?",
        [operation],
        |r| r.get(0),
    )?;
    if registered {
        sessions::cancel_unclaimed(db, dir, operation, reason)?;
    }
    // A v1 insertion is already accepted. Cancel only its still queued execution.
    db.execute(
        "UPDATE compat_dispatch SET state='cancelled',ended_at=?2,stop_reason='cancelled'
         WHERE state='queued' AND (session_id,input_ordinal) IN (
            SELECT o.session_id,h.ordinal FROM operations o JOIN compat_history h
            ON h.session_id=o.session_id AND h.input_key=o.request_key WHERE o.id=?1)",
        params![operation, now()],
    )?;
    Ok(())
}

pub(crate) fn cancel_member(
    db: &Connection,
    dir: &Path,
    member: &str,
    reason: &str,
) -> DbResult<()> {
    let mut query = db.prepare("SELECT operation_id FROM work_deliveries WHERE member_id=?")?;
    let operations = query
        .query_map([member], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for operation in operations {
        cancel_operation(db, dir, &operation, reason)?;
    }
    Ok(())
}

pub(crate) fn cancel_work(db: &Connection, dir: &Path, work: &str, reason: &str) -> DbResult<()> {
    let mut query = db.prepare("SELECT DISTINCT member_id FROM work_deliveries WHERE work_id=?")?;
    let members = query
        .query_map([work], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for member in members {
        cancel_member(db, dir, &member, reason)?;
    }
    Ok(())
}

impl Store {
    pub async fn append_entry(&self, request: EntryRequest) -> Result<EntryRegistration> {
        self.write(move |db, dir| register(db, dir, request)).await
    }

    pub async fn entry(&self, work: String, entry: String) -> Result<Value> {
        self.read(move |db, dir| view(db, dir, &work, &entry)).await
    }

    pub async fn entries(&self, work: String, after: Option<i64>) -> Result<Value> {
        if after.is_some_and(|after| after < 0) {
            return Err(Fault::invalid("entry cursor must not be negative"));
        }
        self.read(move |db, dir| {
            trees::scope(db, &work)?;
            let after = after.unwrap_or(0);
            let mut query = db.prepare(
                "SELECT sequence,id FROM work_entries WHERE work_id=? AND sequence>? ORDER BY sequence LIMIT 100",
            )?;
            let mut entries = Vec::new();
            let mut cursor = after;
            for row in query.query_map(params![work, after], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
                let (sequence, entry) = row?;
                entries.push(view(db, dir, &work, &entry)?);
                cursor = sequence;
            }
            Ok(json!({"entries":entries,"nextAfter":cursor}))
        }).await
    }
}

impl Store {
    pub async fn pending_deliveries(&self) -> Result<Vec<(Dispatch, Vec<Value>)>> {
        self.read(move |db, dir| {
            let mut query = db.prepare(
                "SELECT o.session_id,o.id,o.request_key,e.content FROM work_deliveries d
                 JOIN work_entries e ON e.id=d.entry_id
                 JOIN operations o ON o.id=d.operation_id
                 JOIN work_nodes n ON n.id=d.member_id
                 JOIN works w ON w.id=d.work_id
                 WHERE w.state='active' AND n.retired_at IS NULL
                 AND (w.input_operation_id IS NULL OR w.input_operation_id<>o.id) AND (
                    o.status='registered' OR EXISTS (
                        SELECT 1 FROM compat_history h JOIN compat_dispatch c
                          ON c.session_id=h.session_id AND c.input_ordinal=h.ordinal
                        WHERE h.session_id=o.session_id AND h.input_key=o.request_key AND c.state='queued'
                    )
                 ) ORDER BY e.sequence,d.member_id",
            )?;
            let mut rows = query.query([])?;
            let mut pending = Vec::new();
            while let Some(row) = rows.next()? {
                let body: String = row.get(3)?;
                pending.push((
                    Dispatch { session:row.get(0)?,operation:row.get(1)?,key:row.get(2)? },
                    serde_json::from_value(payload::get(db,dir,&body)?)?,
                ));
            }
            Ok(pending)
        }).await
    }

    pub async fn reject_pending_delivery(&self, operation: String, reason: String) -> Result<()> {
        self.write(move |db, dir| {
            let registered: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM operations WHERE id=? AND status='registered')",
                [&operation],
                |r| r.get(0),
            )?;
            if registered {
                sessions::finish(db, dir, &operation, "rejected", &json!({"reason":reason}))?;
            }
            Ok(())
        })
        .await
    }
}
