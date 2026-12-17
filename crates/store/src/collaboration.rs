//! Membership checks shared by each collaboration transaction.
use crate::{Store, trees, works};
pub(crate) use agentmux_core::persistence::MemberGrant;
use agentmux_core::{ErrorKind, Fault, Identity, Result};
use anyhow::Result as DbResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(crate) fn authorize(db: &Connection, grant: &MemberGrant, work: &str) -> DbResult<()> {
    if grant.work != work {
        return Err(Fault::new(
            ErrorKind::Forbidden,
            "membership belongs to a different Work",
        )
        .into());
    }
    let permitted: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_nodes n JOIN works w ON w.id=n.work_id
         JOIN sessions s ON s.id=n.session_id WHERE n.id=?1 AND n.work_id=?2
         AND n.session_id=?3 AND s.connection_id=?4 AND n.retired_at IS NULL
         AND w.state='active' AND s.closed_at IS NULL)",
        params![grant.member, work, grant.session, grant.connection],
        |r| r.get(0),
    )?;
    if !permitted {
        return Err(Fault::new(
            ErrorKind::Unauthorized,
            "Work membership credential is no longer active",
        )
        .into());
    }
    Ok(())
}

pub(crate) fn authorize_result(
    db: &Connection,
    grant: Option<&MemberGrant>,
    work: &str,
) -> DbResult<()> {
    if let Some(grant) = grant {
        authorize(db, grant, work)?;
        let designated: Option<String> = db.query_row(
            "SELECT result_member_id FROM works WHERE id=?",
            [work],
            |r| r.get(0),
        )?;
        if designated.as_deref() != Some(&grant.member) {
            return Err(Fault::new(
                ErrorKind::Forbidden,
                "only the designated member can publish or close the Work",
            )
            .into());
        }
    }
    Ok(())
}

pub(crate) fn caller(actor: &Identity) -> String {
    actor
        .credential_id
        .as_ref()
        .map(|id| format!("credential:{id}"))
        .unwrap_or_else(|| actor.actor.clone())
}

impl Store {
    pub async fn member_for_session(
        &self,
        session: String,
        connection: String,
    ) -> Result<Option<MemberGrant>> {
        self.read(move |db, _| {
            db.query_row(
                "SELECT n.work_id,n.id FROM work_nodes n JOIN works w ON w.id=n.work_id
                 JOIN sessions s ON s.id=n.session_id WHERE n.session_id=?1 AND s.connection_id=?2
                 AND n.retired_at IS NULL AND w.state='active' AND s.closed_at IS NULL",
                params![session, connection],
                |r| {
                    Ok(MemberGrant {
                        work: r.get(0)?,
                        member: r.get(1)?,
                        session: session.clone(),
                        connection: connection.clone(),
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
        .await
    }

    pub async fn member_context(&self, grant: MemberGrant) -> Result<Value> {
        self.read(move |db, _| {
            authorize(db, &grant, &grant.work)?;
            let (name, role, designated): (String, String, bool) = db.query_row(
                "SELECT n.name,n.responsibility,w.result_member_id IS n.id FROM work_nodes n
                 JOIN works w ON w.id=n.work_id WHERE n.id=?",
                [&grant.member],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            Ok(json!({"workId":grant.work,"agentInstanceId":grant.member,
                "name":name,"responsibility":role,"canPublishResult":designated}))
        })
        .await
    }

    pub async fn member_directory(&self, grant: MemberGrant, work: String) -> Result<Value> {
        self.read(move |db, _| {
            authorize(db, &grant, &work)?;
            trees::view(db, &trees::scope(db, &work)?, trees::TreeView::Directory)
        })
        .await
    }

    pub async fn member_work(&self, grant: MemberGrant, work: String) -> Result<Value> {
        self.read(move |db, dir| {
            authorize(db, &grant, &work)?;
            works::snapshot(db, dir, &work)
        })
        .await
    }
}
