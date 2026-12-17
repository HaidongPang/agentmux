use crate::{Store, now, payload::digest};
use agentmux_core::{ErrorKind, Fault, Identity, Result, id};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
impl Store {
    pub async fn issue(&self, name: String, token: &str) -> Result<Value> {
        if name.trim().is_empty() {
            return Err(Fault::invalid("device name is required"));
        }
        let hash = digest(token.as_bytes());
        self.write(move |db, _| {
            let key = id();
            db.execute(
                "INSERT INTO owner_credentials (id, device_name, token_digest, audience,
                 issued_at) VALUES (?1, ?2, ?3, 'management', ?4)",
                params![key, name, hash, now()],
            )?;
            Ok(json!({"deviceId":key,"name":name}))
        })
        .await
    }
    pub async fn authenticate(&self, token: &str) -> Result<Identity> {
        let hash = digest(token.as_bytes());
        self.read(move |db, _| {
            let id: String = db
                .query_row(
                    "SELECT id FROM owner_credentials
                 WHERE token_digest=?1
                 AND audience='management'
                 AND revoked_at IS NULL
                 AND (expires_at IS NULL OR expires_at>?2)",
                    params![hash, now()],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    Fault::new(
                        ErrorKind::Unauthorized,
                        "invalid or revoked device credential",
                    )
                })?;
            Ok(Identity {
                actor: "device".into(),
                credential_id: Some(id),
            })
        })
        .await
    }
    pub async fn devices(&self) -> Result<Value> {
        self.read(|db, _| {
            let mut query = db.prepare(
                "SELECT id, device_name, issued_at, revoked_at FROM owner_credentials ORDER BY issued_at, id",
            )?;
            let rows = query.query_map([], |row| Ok(json!({
                "deviceId": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "issuedAt": row.get::<_, i64>(2)?,
                "revokedAt": row.get::<_, Option<i64>>(3)?,
            })))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(json!({"devices": rows}))
        }).await
    }
    pub async fn revoke(&self, id: String) -> Result<Value> {
        self.write(move |db, _| {
            if db.execute(
                "UPDATE owner_credentials SET revoked_at=coalesce(revoked_at,?1) WHERE id=?2",
                params![now(), id],
            )? == 0
            {
                return Err(Fault::missing("unknown device").into());
            }
            Ok(json!({"deviceId":id,"revoked":true}))
        })
        .await
    }
    pub async fn device_active(&self, id: String) -> Result<bool> {
        self.read(move |db, _| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1
                 FROM owner_credentials
                 WHERE id=?1 AND revoked_at IS NULL
                 AND (expires_at IS NULL OR expires_at>?2))",
                params![id, now()],
                |r| r.get(0),
            )?)
        })
        .await
    }
}
