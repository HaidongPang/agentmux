use crate::now;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub(crate) fn json_digest(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"1:application/json\0");
    hash.update(bytes);
    hex::encode(hash.finalize())
}
pub(crate) fn put(db: &Connection, dir: &Path, value: &Value) -> Result<String> {
    let bytes = serde_json::to_vec(value)?;
    let id = json_digest(&bytes);
    let (inline, relative) = if bytes.len() <= 64 * 1024 {
        (Some(bytes.as_slice()), None)
    } else {
        let blobs = dir.join("payloads");
        let final_path = blobs.join(&id);
        if !final_path.exists() {
            let tmp = blobs.join(format!(".{}.tmp", agentmux_core::id()));
            let result = (|| -> Result<()> {
                let mut file = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&tmp)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                fs::rename(&tmp, final_path)?;
                fs::File::open(&blobs)?.sync_all()?;
                Ok(())
            })();
            if let Err(error) = result {
                let _ = fs::remove_file(tmp);
                return Err(error);
            }
        }
        (None, Some(id.as_str()))
    };
    db.execute(
        "INSERT OR IGNORE INTO payloads(id, media_type, byte_len, inline_bytes,
                 relative_path, created_at)
                 VALUES (?1, 'application/json', ?2, ?3, ?4, ?5)",
        params![id, bytes.len() as i64, inline, relative, now()],
    )?;
    Ok(id)
}
pub(crate) fn get(db: &Connection, dir: &Path, id: &str) -> Result<Value> {
    let (inline, path): (Option<Vec<u8>>, Option<String>) = db.query_row(
        "SELECT inline_bytes,relative_path FROM payloads WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let bytes = match inline {
        Some(v) => v,
        None => {
            ensure!(
                path.as_deref() == Some(id)
                    && id.len() == 64
                    && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid payload reference"
            );
            fs::read(dir.join("payloads").join(id))?
        }
    };
    ensure!(
        json_digest(&bytes) == id,
        "persisted JSON payload digest mismatch"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
