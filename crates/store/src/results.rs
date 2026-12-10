//! A conclusion is durable Work data with an authenticated, replayable write.
use crate::{MemberGrant, Store, collaboration, now, payload, trees, works};
pub(crate) use agentmux_core::persistence::PublishResult;
use agentmux_core::{ErrorKind, Fault, Result, validate_key};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn latest_entry(db: &Connection, work: &str) -> DbResult<Option<String>> {
    Ok(db.query_row(
        "SELECT e.id FROM work_entries e WHERE e.work_id=? AND NOT EXISTS(SELECT 1 FROM work_messages m WHERE m.entry_id=e.id) ORDER BY e.sequence DESC LIMIT 1",
        [work], |r| r.get(0),
    ).optional()?)
}

pub(crate) fn snapshot(db: &Connection, dir: &Path, work: &str) -> DbResult<Option<Value>> {
    let result = db.query_row(
        "SELECT text_body,entry_id,actor,credential_id,member_id,submitted_at FROM work_results WHERE work_id=?",
        [work], |r| Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?,
                        r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,i64>(5)?)),
    ).optional()?;
    result.map(|(body,entry,actor,credential,member,at)| {
        Ok(json!({"text":payload::get(db,dir,&body)?,"entryId":entry,
            "submittedBy":{"actor":actor,"credentialId":credential,"agentInstanceId":member},"submittedAt":at}))
    }).transpose()
}

impl Store {
    pub async fn publish_result(&self, input: PublishResult) -> Result<Value> {
        validate_key(&input.request_key)?;
        if input.text.trim().is_empty() {
            return Err(Fault::invalid("result text is required"));
        }
        self.write(move |db,dir| {
            collaboration::authorize_result(db,input.member.as_ref(),&input.work)?;
            let actor = input.member.as_ref().map(MemberGrant::identity).unwrap_or(input.actor);
            let member = input.member.as_ref().map(|member| member.member.as_str());
            let caller = collaboration::caller(&actor);
            let digest = payload::json_digest(&serde_json::to_vec(&input.text)?);
            let prior: Option<(String,String)> = db.query_row(
                "SELECT digest,response FROM work_result_writes WHERE work_id=? AND caller=? AND request_key=?",
                params![input.work,caller,input.request_key], |r| Ok((r.get(0)?,r.get(1)?)),
            ).optional()?;
            if let Some((recorded,response)) = prior {
                if recorded != digest {
                    return Err(Fault::conflict("request key already used with different result text").into());
                }
                return payload::get(db,dir,&response);
            }
            trees::scope(db,&input.work)?.require_active()?;
            let revision: i64 = db.query_row("SELECT revision FROM works WHERE id=?", [&input.work], |r| r.get(0))?;
            if revision != input.expected_revision {
                return Err(Fault::new(ErrorKind::PreconditionFailed,"work revision changed").into());
            }
            let entry = latest_entry(db,&input.work)?;
            let text = payload::put(db,dir,&json!(input.text))?;
            let timestamp = now();
            db.execute(
                "INSERT INTO work_results(work_id,text_body,entry_id,actor,credential_id,member_id,submitted_at)
                 VALUES(?,?,?,?,?,?,?) ON CONFLICT(work_id) DO UPDATE SET
                 text_body=excluded.text_body,entry_id=excluded.entry_id,actor=excluded.actor,
                 credential_id=excluded.credential_id,member_id=excluded.member_id,submitted_at=excluded.submitted_at",
                params![input.work,text,entry,actor.actor,actor.credential_id,member,timestamp],
            )?;
            db.execute("UPDATE works SET revision=revision+1,updated_at=?2 WHERE id=?1",params![input.work,timestamp])?;
            let answer = works::snapshot(db,dir,&input.work)?;
            let response = payload::put(db,dir,&answer)?;
            db.execute(
                "INSERT INTO work_result_writes(work_id,caller,request_key,digest,response,created_at) VALUES(?,?,?,?,?,?)",
                params![input.work,caller,input.request_key,digest,response,timestamp],
            )?;
            Ok(answer)
        }).await
    }
}
