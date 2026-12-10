//! Addressed Work messages share the durable Entry delivery queue.
use crate::{
    MemberGrant, Store, collaboration,
    entries::{self, EntryRequest},
    now, payload,
};
pub(crate) use agentmux_core::persistence::{MessageRegistration, NewMessage};
use agentmux_core::{ErrorKind, Fault, Result, id, validate_key};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

fn view(
    db: &Connection,
    dir: &Path,
    work: &str,
    message: &str,
    visible_to: Option<&str>,
) -> DbResult<Value> {
    let record = db.query_row(
        "SELECT sender_id,recipient_id,text_body,entry_id,actor,credential_id,created_at
         FROM work_messages WHERE work_id=?1 AND id=?2 AND (?3 IS NULL OR sender_id=?3 OR recipient_id=?3)",
        params![work,message,visible_to], |r| Ok((
            r.get::<_,Option<String>>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,
            r.get::<_,String>(4)?,r.get::<_,Option<String>>(5)?,r.get::<_,i64>(6)?,
        )),
    ).optional()?.ok_or_else(|| Fault::missing("message not found in this Work"))?;
    let (sender, recipient, body, entry, actor, credential, timestamp) = record;
    let delivery = entries::view(db, dir, work, &entry)?["deliveries"][0].clone();
    Ok(json!({
        "workId":work,"messageId":message,"senderId":sender,"recipientId":recipient,
        "text":payload::get(db,dir,&body)?,"entryId":entry,
        "createdBy":{"actor":actor,"credentialId":credential},"createdAt":timestamp,"delivery":delivery,
    }))
}

impl Store {
    pub async fn send_message(&self, request: NewMessage) -> Result<MessageRegistration> {
        validate_key(&request.request_key)?;
        if request.text.trim().is_empty() {
            return Err(Fault::invalid("message text is required"));
        }
        self.write(move |db,dir| {
            if let Some(member) = &request.member {
                collaboration::authorize(db,member,&request.work)?;
            }
            let actor = request.member.as_ref().map(MemberGrant::identity).unwrap_or(request.actor);
            let sender = request.member.as_ref().map(|member| member.member.as_str());
            let caller = collaboration::caller(&actor);
            let digest = payload::json_digest(&serde_json::to_vec(&(&request.recipient,&request.text))?);
            let prior: Option<(String,String)> = db.query_row(
                "SELECT id,digest FROM work_messages WHERE work_id=? AND caller=? AND request_key=?",
                params![request.work,caller,request.request_key], |r| Ok((r.get(0)?,r.get(1)?)),
            ).optional()?;
            if let Some((message, recorded)) = prior {
                if recorded != digest {
                    return Err(Fault::conflict("request key already used for a different message").into());
                }
                return Ok(MessageRegistration {
                    receipt:view(db,dir,&request.work,&message,sender)?,content:Vec::new(),dispatch:Vec::new(),
                });
            }
            let message = id();
            // A recipient sees the actual sender ID in its ACP input and can reply to it.
            let origin = sender.unwrap_or("project operator");
            let content = vec![json!({"type":"text","text":format!(
                "AgentMux Work {}. Message {} from {}.\n\n{}",
                request.work,message,origin,request.text
            )})];
            let entry = entries::register(db,dir,EntryRequest {
                work:request.work.clone(), key:format!("message-{message}"),
                recipients:Some(vec![request.recipient.clone()]), content:content.clone(), actor:actor.clone(),
            })?;
            let entry_id = entry.receipt["entryId"].as_str().ok_or_else(|| Fault::internal("message entry has no ID"))?;
            let body = payload::put(db,dir,&json!(request.text))?;
            db.execute(
                "INSERT INTO work_messages(id,work_id,sender_id,recipient_id,actor,credential_id,caller,request_key,digest,text_body,entry_id,created_at)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                params![message,request.work,sender,request.recipient,actor.actor,actor.credential_id,
                        caller,request.request_key,digest,body,entry_id,now()],
            )?;
            Ok(MessageRegistration {
                receipt:view(db,dir,&request.work,&message,sender)?,content,dispatch:entry.dispatch,
            })
        }).await
    }

    pub async fn work_message(
        &self,
        work: String,
        message: String,
        grant: Option<MemberGrant>,
    ) -> Result<Value> {
        self.read(move |db, dir| {
            if let Some(member) = &grant {
                collaboration::authorize(db, member, &work)?;
            }
            view(
                db,
                dir,
                &work,
                &message,
                grant.as_ref().map(|m| m.member.as_str()),
            )
        })
        .await
    }

    pub async fn work_messages(
        &self,
        work: String,
        recipient: Option<String>,
        after: Option<i64>,
        grant: Option<MemberGrant>,
    ) -> Result<Value> {
        if after.is_some_and(|n| n < 0) {
            return Err(Fault::invalid("message cursor must not be negative"));
        }
        self.read(move |db, dir| {
            let recipient = if let Some(member) = &grant {
                collaboration::authorize(db, member, &work)?;
                if recipient
                    .as_ref()
                    .is_some_and(|recipient| recipient != &member.member)
                {
                    return Err(
                        Fault::new(ErrorKind::Forbidden, "members read their own inbox").into(),
                    );
                }
                Some(member.member.as_str())
            } else {
                crate::trees::scope(db, &work)?;
                recipient.as_deref()
            };
            let mut cursor = after.unwrap_or(0);
            let mut query = db.prepare(
                "SELECT sequence,id FROM work_messages WHERE work_id=?1 AND sequence>?2
                 AND (?3 IS NULL OR recipient_id=?3) ORDER BY sequence LIMIT 100",
            )?;
            let mut messages = Vec::new();
            for record in query.query_map(params![work, cursor, recipient], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })? {
                let (sequence, message) = record?;
                messages.push(view(db, dir, &work, &message, None)?);
                cursor = sequence;
            }
            Ok(json!({"messages":messages,"nextAfter":cursor}))
        })
        .await
    }
}
