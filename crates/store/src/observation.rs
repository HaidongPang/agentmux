use crate::projection::{entity, project};
use crate::{Store, now, payload, sessions::load_session};
use agentmux_core::{Cursor, Event, EventPage, Fault, Position, Result};
use anyhow::{Result as DbResult, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) struct Origin<'a> {
    pub source: &'a str,
    pub mode: &'a str,
}
impl Origin<'static> {
    pub const PLATFORM: Self = Self {
        source: "platform",
        mode: "live",
    };
    pub const LEGACY: Self = Self {
        source: "compat_v1",
        mode: "live",
    };
}
pub(crate) fn event(
    db: &Connection,
    dir: &Path,
    session: &str,
    kind: &str,
    origin: Origin,
    body: &Value,
    operation: Option<&str>,
) -> DbResult<i64> {
    let blob = payload::put(db, dir, body)?;
    let n = db.execute(
        "INSERT INTO events(project_id, agent_id, session_id, connection_id,
                 operation_id, backend_session_id, source, delivery_mode, kind, received_at,
                 body) SELECT project_id, agent_id, id, connection_id, ?2, backend_session_id,
                 ?3, ?4, ?5, ?6, ?7 FROM sessions
                 WHERE id=?1",
        params![
            session,
            operation,
            origin.source,
            origin.mode,
            kind,
            now(),
            blob
        ],
    )?;
    ensure!(n == 1, "missing event session");
    Ok(db.last_insert_rowid())
}
fn cursor(db: &Connection, session: &str) -> DbResult<(Cursor, i64)> {
    Ok(db.query_row(
        "SELECT instance_id,stream_epoch,high_seq,pruned_through FROM store_meta",
        [],
        |r| {
            Ok((
                Cursor {
                    instance: r.get(0)?,
                    epoch: r.get(1)?,
                    session: session.into(),
                    seq: r.get(2)?,
                },
                r.get(3)?,
            ))
        },
    )?)
}
fn compact(db: &Connection, dir: &Path, s: &str) -> DbResult<Value> {
    let state = load_session(db, dir, s)?;
    let parent = Store::child_info(db, s)?;
    Ok(json!({
        "sessionId": s,
        "parentId": parent,
        "projectId": state.launch.project,
        "agentId": state.launch.agent,
        "connectionId": state.connection,
        "controlRev": state.control_rev,
        "lifecycle": state.lifecycle,
        "backendSessionId": state.backend,
    }))
}
impl Store {
    pub async fn sessions(&self, project: Option<String>) -> Result<Value> {
        self.read(move |db, dir| {
            let mut q = db.prepare(
                "SELECT id FROM sessions
                 WHERE (?1 IS NULL OR project_id=?1)
                 ORDER BY created_at, id",
            )?;
            let mut list = vec![];
            for row in q.query_map([project], |r| r.get::<_, String>(0))? {
                list.push(compact(db, dir, &row?)?);
            }
            Ok(json!({"sessions":list}))
        })
        .await
    }
    pub async fn snapshot(&self, s: String) -> Result<Value> {
        self.read(move |db, dir| {
            let mut info = compact(db, dir, &s)?;
            let generation: i64 = db.query_row(
                "SELECT active_view_gen FROM sessions WHERE id=?",
                [&s],
                |r| r.get(0),
            )?;
            let mut q = db.prepare(
                "SELECT kind, entity_key, body
                 FROM entity_views WHERE session_id=?
                 AND gen=? ORDER BY last_seq, kind, entity_key",
            )?;
            let mut entities = vec![];
            let mut foreground = json!({"state":"unknown"});
            for row in q.query_map(params![s, generation], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (kind, key, body) = row?;
                let value = payload::get(db, dir, &body)?;
                if kind == "foreground" {
                    foreground = value.clone();
                }
                entities.push(json!({"kind":kind,"key":key,"value":value}));
            }
            let (pos, _) = cursor(db, &s)?;
            info["entities"] = json!(entities);
            info["foreground"] = foreground;
            info["viewGeneration"] = json!(generation);
            let mut operations =
                db.prepare("SELECT id FROM operations WHERE session_id=? ORDER BY created_at,id")?;
            let mut outcomes = vec![];
            for r in operations.query_map([&s], |r| r.get::<_, String>(0))? {
                outcomes.push(super::sessions::outcome(db, dir, &r?)?);
            }
            info["operations"] = json!(outcomes);
            info["freshness"] = json!(if info["lifecycle"] == "active" {
                "live"
            } else {
                "last_known"
            });
            info["cursor"] = json!(pos);
            info["interactions"] = super::interactions::list(db, dir, None, Some(&s))?;
            Ok(info)
        })
        .await
    }
    pub async fn events(&self, s: String, position: Position, limit: u16) -> Result<EventPage> {
        if !(1..=256).contains(&limit) {
            return Err(Fault::invalid("limit must be between 1 and 256"));
        }
        self.read(move |db, dir| {
            let (mut end, pruned) = cursor(db, &s)?;
            let exists: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)",
                [&s],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(Fault::missing("session not found").into());
            }
            let start = match position {
                Position::Start => 0,
                Position::Sequence(sequence) => sequence,
                Position::Cursor(cursor) => {
                    if cursor.instance != end.instance
                        || cursor.epoch != end.epoch
                        || cursor.session != s
                    {
                        return Err(
                            Fault::conflict("cursor scope changed; refresh snapshot").into()
                        );
                    }
                    cursor.seq
                }
            };
            if start < pruned || start > end.seq {
                return Err(Fault::conflict(
                    "cursor expired or exceeds current history; refresh snapshot",
                )
                .into());
            }
            let mut query = db.prepare(
                "SELECT seq, kind, source, delivery_mode, received_at, body FROM events
                 WHERE session_id=? AND seq>? ORDER BY seq LIMIT ?",
            )?;
            let mut rows = query.query(params![s, start, limit])?;
            let mut events = Vec::new();
            while let Some(row) = rows.next()? {
                let event = Event {
                    seq: row.get(0)?,
                    session_id: s.clone(),
                    kind: row.get(1)?,
                    source: row.get(2)?,
                    delivery_mode: row.get(3)?,
                    received_at: row.get(4)?,
                    body: payload::get(db, dir, &row.get::<_, String>(5)?)?,
                };
                let last = event.kind == "view_replaced" || events.len() + 1 == usize::from(limit);
                let sequence = event.seq;
                events.push(event);
                if last {
                    end.seq = sequence;
                    break;
                }
            }
            Ok(EventPage {
                events,
                next_cursor: end,
            })
        })
        .await
    }
    pub async fn observe(
        &self,
        s: String,
        c: String,
        mut update: Value,
        version: u8,
    ) -> Result<()> {
        self.write(move |db, dir| {
            let active: Option<i64> = db
                .query_row(
                    "SELECT active_view_gen FROM sessions WHERE id=? AND connection_id=?",
                    params![s, c],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(active) = active else { return Ok(()) };
            let building: Option<(i64, Option<i64>)> = db
                .query_row(
                    "SELECT gen, replay_end_seq
                 FROM view_generations
                 WHERE session_id=? AND connection_id=?
                 AND state='building'",
                    params![s, c],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let generation = building.map_or(active, |b| b.0);
            let mode = if building.is_some_and(|b| b.1.is_none()) {
                "replay"
            } else {
                "live"
            };
            let source = if version == 1 {
                "compat_v1"
            } else {
                "native_v2"
            };
            update["viewGeneration"] = json!(generation);
            let kind = update["sessionUpdate"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned();
            if kind == "subagent_update"
                && mode == "live"
                && let Some(native) = update["sessionId"].as_str()
            {
                let child = super::children::declare(db, &s, &c, native)?;
                update["platformSessionId"] = json!(child);
            }
            let seq = event(db, dir, &s, &kind, Origin { source, mode }, &update, None)?;
            if kind == "replay_complete" {
                db.execute(
                    "UPDATE view_generations
                 SET replay_end_seq=? WHERE session_id=?
                 AND gen=? AND state='building'",
                    params![seq, s, generation],
                )?;
            }
            if version == 1 {
                let ordinal: Option<i64> = db
                    .query_row(
                        "UPDATE compat_sessions
                 SET next_ordinal=next_ordinal+1
                 WHERE session_id=? RETURNING next_ordinal-1",
                        [&s],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(ordinal) = ordinal {
                    let body = payload::put(db, dir, &update)?;
                    let key = entity(&update)
                        .map(|(_, id)| id)
                        .unwrap_or_else(agentmux_core::id);
                    db.execute(
                        "INSERT INTO compat_history(session_id, ordinal, kind, entity_id, body,
                 created_at) VALUES (?, ?, ?, ?, ?, ?)",
                        params![s, ordinal, kind, key, body, now()],
                    )?;
                }
            }
            if let Some((class, key)) = entity(&update) {
                if kind == "plan_removed" {
                    db.execute(
                        "DELETE FROM entity_views
                 WHERE session_id=? AND gen=?
                 AND kind=? AND entity_key=?",
                        params![s, generation, class, key],
                    )?;
                    return Ok(());
                }
                let old: Option<String> = db
                    .query_row(
                        "SELECT body FROM entity_views
                 WHERE session_id=? AND gen=?
                 AND kind=? AND entity_key=?",
                        params![s, generation, class, key],
                        |r| r.get(0),
                    )
                    .optional()?;
                let previous = old
                    .map(|k| payload::get(db, dir, &k))
                    .transpose()?
                    .unwrap_or(Value::Null);
                if kind == "state_update" && mode == "live" {
                    if update["state"] == "idle" && previous["state"] != "idle"
                        || previous["state"] == "idle" && update["state"] != "idle"
                    {
                        db.execute(
                            "UPDATE sessions SET control_rev=control_rev+1 WHERE id=?",
                            [&s],
                        )?;
                    }
                    if building.is_some() {
                        db.execute(
                            "UPDATE view_generations SET synced_seq=? WHERE session_id=? AND gen=?",
                            params![seq, s, generation],
                        )?;
                    }
                }
                let content = payload::put(db, dir, &project(previous, &update))?;
                db.execute(
                    "INSERT INTO entity_views
                 VALUES (?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(session_id, gen, kind, entity_key) DO UPDATE
                 SET body=excluded.body, last_seq=excluded.last_seq,
                 last_observed_at=excluded.last_observed_at",
                    params![s, generation, class, key, content, seq, now()],
                )?;
            }
            Ok(())
        })
        .await
    }
    pub async fn start_replay(&self, s: String, c: String) -> Result<()> {
        self.write(move |db, _| {
            db.execute(
                "INSERT INTO view_generations(session_id, gen, connection_id, sync_mode, state,
                 started_seq) SELECT ?1, coalesce(max(gen), 0)+1, ?2, 'full', 'building',
                 (SELECT high_seq FROM store_meta)
                 FROM view_generations
                 WHERE session_id=?1",
                params![s, c],
            )?;
            Ok(())
        })
        .await
    }
    pub async fn end_replay(&self, s: String, c: String, success: bool) -> Result<()> {
        self.write(move |db, dir| {
            let generation: Option<i64> = db
                .query_row(
                    "SELECT gen FROM view_generations
                 WHERE session_id=? AND connection_id=?
                 AND state='building' AND replay_end_seq IS NOT NULL
                 AND synced_seq IS NOT NULL",
                    params![s, c],
                    |r| r.get(0),
                )
                .optional()?;
            if success && let Some(generation) = generation {
                db.execute(
                    "UPDATE view_generations
                 SET state='superseded'
                 WHERE session_id=? AND state='active'",
                    [&s],
                )?;
                db.execute(
                    "UPDATE view_generations
                 SET state='active', completed_at=?
                 WHERE session_id=? AND gen=?",
                    params![now(), s, generation],
                )?;
                db.execute(
                    "UPDATE sessions SET active_view_gen=? WHERE id=? AND connection_id=?",
                    params![generation, s, c],
                )?;
                event(
                    db,
                    dir,
                    &s,
                    "view_replaced",
                    Origin::PLATFORM,
                    &json!({"viewGeneration":generation}),
                    None,
                )?;
            } else {
                db.execute(
                    "UPDATE view_generations
                 SET state='abandoned'
                 WHERE session_id=? AND connection_id=?
                 AND state='building'",
                    params![s, c],
                )?;
                if success {
                    return Ok(false);
                }
            }
            Ok(true)
        })
        .await
        .and_then(|complete| {
            if complete {
                Ok(())
            } else {
                Err(Fault::conflict("incomplete replay; previous view retained"))
            }
        })
    }
}
