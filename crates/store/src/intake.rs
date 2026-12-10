//! Persistent event intake and the receipt for each configured subscription.
use crate::{Store, entries, now, payload};
pub(crate) use agentmux_core::persistence::{PendingEvent, PlannedSubscription};
use agentmux_core::{Fault, Identity, Result, id, intake::ProjectEvent};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) struct WorkSelection {
    pub project: String,
    pub key: String,
    pub work: Option<String>,
}

/// Correlation is resolved in the same store transaction that pins the assignment.
pub(crate) fn select_work(db: &Connection, assignment: &str) -> DbResult<WorkSelection> {
    let (project, key, pinned): (String, String, Option<String>) = db.query_row(
        "SELECT project_id,correlation_key,work_id FROM project_event_assignments WHERE id=? AND state='pending'",
        [assignment], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?.ok_or_else(|| Fault::missing("pending event assignment not found"))?;
    let work = if pinned.is_some() {
        pinned
    } else {
        let active: Option<String> = db.query_row(
            "SELECT id FROM works WHERE project_id=?1 AND correlation_key=?2 AND state='active'",
            params![project,key], |r| r.get(0),
        ).optional()?;
        if let Some(work) = &active {
            pin_work(db, assignment, work)?;
        }
        active
    };
    Ok(WorkSelection { project, key, work })
}

pub(crate) fn pin_work(db: &Connection, assignment: &str, work: &str) -> DbResult<()> {
    let changed = db.execute(
        "UPDATE project_event_assignments SET work_id=?2,updated_at=?3
         WHERE id=?1 AND state='pending' AND (work_id IS NULL OR work_id=?2)",
        params![assignment, work, now()],
    )?;
    if changed != 1 {
        return Err(Fault::conflict("event assignment already selected a different Work").into());
    }
    Ok(())
}

fn show(db: &Connection, dir: &Path, project: &str, event: &str) -> DbResult<Value> {
    let (body, when, actor, credential): (String, i64, String, Option<String>) = db.query_row(
        "SELECT body,received_at,actor,credential_id FROM incoming_events WHERE project_id=? AND id=?",
        params![project,event], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).optional()?.ok_or_else(|| Fault::missing("project event not found"))?;
    let mut dispositions = Vec::new();
    let mut query = db.prepare(
        "SELECT subscription_id,state,correlation_key,work_id,entry_id,reason,updated_at
         FROM project_event_assignments WHERE project_id=? AND event_id=? ORDER BY rowid",
    )?;
    let mut rows = query.query(params![project, event])?;
    while let Some(row) = rows.next()? {
        let work: Option<String> = row.get(3)?;
        let entry: Option<String> = row.get(4)?;
        let details = work
            .as_deref()
            .zip(entry.as_deref())
            .map(|(work, entry)| entries::view(db, dir, work, entry))
            .transpose()?;
        dispositions.push(json!({
            "subscriptionId":row.get::<_, String>(0)?,
            "state":row.get::<_, String>(1)?,
            "correlationKey":row.get::<_, Option<String>>(2)?,
            "workId":work,"entryId":entry,"entry":details,
            "reason":row.get::<_, Option<String>>(5)?,"updatedAt":row.get::<_, i64>(6)?,
        }));
    }
    Ok(json!({
        "eventId":event,"projectId":project,"receivedAt":when,"event":payload::get(db,dir,&body)?,
        "receivedFrom":{"actor":actor,"credentialId":credential},"dispositions":dispositions,
    }))
}

impl Store {
    pub async fn admit_event(
        &self,
        project: String,
        event: ProjectEvent,
        actor: Identity,
        plans: Vec<PlannedSubscription>,
    ) -> Result<Value> {
        event.validate()?;
        self.write(move |db, dir| {
            let body = serde_json::to_value(&event)?;
            let digest = payload::json_digest(&serde_json::to_vec(&body)?);
            let previous: Option<(String, String)> = db.query_row(
                "SELECT id,body FROM incoming_events WHERE project_id=? AND source=? AND source_id=?",
                params![project,event.source,event.id], |r| Ok((r.get(0)?,r.get(1)?)),
            ).optional()?;
            if let Some((event_id, old)) = previous {
                if old != digest {
                    return Err(Fault::conflict("event identity was already used with a different body").into());
                }
                return show(db, dir, &project, &event_id);
            }
            let active: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=? AND archived_at IS NULL)",
                [&project], |r| r.get(0),
            )?;
            if !active {
                return Err(Fault::missing("project not found").into());
            }
            let received = now();
            let event_id = id();
            let body = payload::put(db, dir, &body)?;
            db.execute(
                "INSERT INTO incoming_events(id,project_id,source,source_id,body,actor,credential_id,received_at)
                 VALUES(?,?,?,?,?,?,?,?)",
                params![event_id,project,event.source,event.id,body,actor.actor,actor.credential_id,received],
            )?;
            for plan in plans {
                let (state, reason) = if plan.correlation.is_some() { ("pending", None) } else { ("skipped", Some("event did not match")) };
                db.execute(
                    "INSERT INTO project_event_assignments(id,project_id,event_id,subscription_id,correlation_key,state,reason,updated_at)
                     VALUES(?,?,?,?,?,?,?,?)",
                    params![id(),project,event_id,plan.id,plan.correlation,state,reason,received],
                )?;
            }
            show(db, dir, &project, &event_id)
        }).await
    }

    pub async fn project_event(&self, project: String, event: String) -> Result<Value> {
        self.read(move |db, dir| show(db, dir, &project, &event))
            .await
    }

    pub async fn project_events(&self, project: String, after: Option<i64>) -> Result<Value> {
        if after.is_some_and(|n| n < 0) {
            return Err(Fault::invalid("event cursor must not be negative"));
        }
        self.read(move |db, dir| {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)", [&project], |r| r.get(0))?;
            if !exists { return Err(Fault::missing("project not found").into()); }
            let mut cursor = after.unwrap_or(0);
            let mut query = db.prepare("SELECT sequence,id FROM incoming_events WHERE project_id=? AND sequence>? ORDER BY sequence LIMIT 100")?;
            let mut events = Vec::new();
            for row in query.query_map(params![project,cursor], |r| Ok((r.get::<_, i64>(0)?,r.get::<_, String>(1)?)))? {
                let (sequence, event) = row?;
                events.push(show(db,dir,&project,&event)?);
                cursor = sequence;
            }
            Ok(json!({"events":events,"nextAfter":cursor}))
        }).await
    }

    pub async fn pending_events(&self) -> Result<Vec<PendingEvent>> {
        self.read(move |db, dir| {
            let mut query = db.prepare(
                "SELECT a.id,a.project_id,a.subscription_id,e.body,e.actor,e.credential_id
                 FROM project_event_assignments a JOIN incoming_events e ON e.id=a.event_id
                 WHERE a.state='pending' ORDER BY a.rowid LIMIT 32",
            )?;
            let mut rows = query.query([])?;
            let mut pending = Vec::new();
            while let Some(row) = rows.next()? {
                let body: String = row.get(3)?;
                pending.push(PendingEvent {
                    assignment: row.get(0)?,
                    project: row.get(1)?,
                    subscription: row.get(2)?,
                    event: serde_json::from_value(payload::get(db, dir, &body)?)?,
                    actor: Identity {
                        actor: row.get(4)?,
                        credential_id: row.get(5)?,
                    },
                });
            }
            Ok(pending)
        })
        .await
    }

    pub async fn event_work(&self, assignment: String) -> Result<Option<String>> {
        self.write(move |db, _| Ok(select_work(db, &assignment)?.work))
            .await
    }

    pub async fn settle_event(
        &self,
        assignment: String,
        outcome: std::result::Result<String, String>,
    ) -> Result<()> {
        self.write(move |db, _| {
            let (state, entry, reason) = match outcome {
                Ok(entry) => ("admitted", Some(entry), None),
                Err(reason) => ("failed", None, Some(reason)),
            };
            db.execute(
                "UPDATE project_event_assignments SET state=?2,entry_id=?3,reason=?4,updated_at=?5
                 WHERE id=?1 AND state='pending'",
                params![assignment, state, entry, reason, now()],
            )?;
            Ok(())
        })
        .await
    }
}
