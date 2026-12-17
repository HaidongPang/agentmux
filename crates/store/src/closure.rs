use crate::{
    Store, now,
    sessions::{complete_attempt, finish},
};
use agentmux_core::{Fault, Result};
use rusqlite::params;
use serde_json::{Value, json};

impl Store {
    pub async fn refuse_close(
        &self,
        s: String,
        conn: String,
        op: String,
        attempt: String,
        status: &'static str,
        body: Value,
    ) -> Result<()> {
        self.write(move |db, dir| {
            if status == "rejected" {
                db.execute(
                    "UPDATE sessions SET lifecycle='active', control_rev=control_rev+1
                     WHERE id=? AND connection_id=? AND lifecycle='closing'",
                    params![s, conn],
                )?;
            }
            complete_attempt(db, &attempt, status, None)?;
            finish(db, dir, &op, status, &body)
        })
        .await
    }

    /// A backend may exit immediately after acknowledging close. A detached
    /// connection can complete this operation only while its original binding still matches.
    pub async fn close_session(
        &self,
        s: String,
        conn: String,
        op: String,
        attempt: String,
        phase: &'static str,
    ) -> Result<()> {
        self.write(move |db, dir| {
            let changed = db.execute(
                "UPDATE sessions SET lifecycle='closed', closed_at=?, control_rev=control_rev+1
                 WHERE id=? AND (connection_id=? OR connection_id IS NULL)
                 AND EXISTS(SELECT 1 FROM operations WHERE id=? AND session_id=sessions.id
                 AND expected_conn=? AND kind='close')",
                params![now(), s, conn, op, conn],
            )?;
            if changed != 1 {
                return Err(Fault::conflict("close target changed").into());
            }
            complete_attempt(db, &attempt, phase, None)?;
            finish(db, dir, &op, "accepted", &json!({"closed":true}))
        })
        .await
    }
}
