use crate::{Store, payload};
use agentmux_core::Result;
use rusqlite::params;
use serde_json::{Value, json};
impl Store {
    /// Only unclaimed commands can be dispatched after a restart. Claims
    /// without a reply are preserved as unknown by disconnect().
    pub async fn registered(&self, session: Option<String>) -> Result<Vec<Value>> {
        self.read(move |db, dir| {
            let mut query = db.prepare(
                "SELECT id, session_id, kind, request_key, input_body FROM operations
                 WHERE status='registered' AND (?1 IS NULL OR session_id=?1) ORDER BY rowid",
            )?;
            let mut rows = query.query(params![session])?;
            let mut operations = Vec::new();
            while let Some(row) = rows.next()? {
                operations.push(json!({
                    "id": row.get::<_, String>(0)?,
                    "session": row.get::<_, String>(1)?,
                    "kind": row.get::<_, String>(2)?,
                    "key": row.get::<_, Option<String>>(3)?,
                    "input": payload::get(db, dir, &row.get::<_, String>(4)?)?,
                }));
            }
            Ok(operations)
        })
        .await
    }
    pub async fn fail_open(
        &self,
        s: String,
        op: String,
        status: &'static str,
        reason: String,
    ) -> Result<()> {
        self.write(move |db, dir| {
            super::sessions::finish(db, dir, &op, status, &json!({"reason":reason}))?;
            db.execute(
                "UPDATE sessions SET lifecycle='disconnected'
                 WHERE id=? AND lifecycle='opening'",
                [&s],
            )?;
            // An input registered ahead of this open has no session left to carry it.
            let active: bool = db.query_row(
                "SELECT lifecycle='active' FROM sessions WHERE id=?",
                [&s],
                |r| r.get(0),
            )?;
            if !active {
                super::sessions::cancel_waiting_inputs(db, dir, &s, "member session did not open")?;
            }
            Ok(())
        })
        .await
    }
}
