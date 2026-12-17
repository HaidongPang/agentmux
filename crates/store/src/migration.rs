use agentmux_core::id;
use anyhow::{Result, bail, ensure};
use rusqlite::Connection;

pub const SCHEMA_VERSION: i64 = 4;
const APPLICATION_ID: i32 = 0x414d5558;
/// Each table with the schema version that introduced it.
const TABLES: &[(i64, &str)] = &[
    (1, "store_meta"),
    (1, "payloads"),
    (1, "owner_credentials"),
    (1, "projects"),
    (1, "launch_profiles"),
    (1, "agents"),
    (1, "connections"),
    (1, "sessions"),
    (1, "operations"),
    (1, "rpc_attempts"),
    (1, "interactions"),
    (1, "events"),
    (1, "view_generations"),
    (1, "entity_views"),
    (1, "compat_sessions"),
    (1, "compat_history"),
    (1, "compat_dispatch"),
    (2, "works"),
    (3, "work_nodes"),
    (3, "work_tree_writes"),
    (3, "work_entries"),
    (3, "work_deliveries"),
    (3, "incoming_events"),
    (3, "project_event_assignments"),
    (4, "work_messages"),
    (4, "work_results"),
    (4, "work_result_writes"),
];

pub(super) fn upgrade(db: &mut Connection) -> Result<()> {
    let current: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let identifier: i32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    ensure!(
        (0..=SCHEMA_VERSION).contains(&current),
        "unsupported database version {current}, expected 1 through {SCHEMA_VERSION} or an empty database"
    );
    if current == 0 {
        let count: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            count == 0 && identifier == 0,
            "unrecognized nonempty database with version 0"
        );
    } else {
        ensure!(
            identifier == APPLICATION_ID,
            "unrecognized database with version {current}"
        );
        for (_, name) in TABLES.iter().filter(|(since, _)| *since <= current) {
            let exists: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
                [name],
                |r| r.get(0),
            )?;
            ensure!(exists, "schema version {current} missing table {name}");
        }
    }
    if current == SCHEMA_VERSION {
        let valid: i64 = db.query_row("SELECT count(*) FROM store_meta WHERE length(instance_id)>0 AND length(stream_epoch)>0 AND pruned_through BETWEEN 0 AND high_seq",[],|r|r.get(0))?;
        ensure!(
            valid == 1,
            "invalid store identity or event watermarks for schema {current}"
        );
        return Ok(());
    }
    let tx = db.transaction()?;
    for version in current + 1..=SCHEMA_VERSION {
        match version {
            1 => {
                tx.execute_batch(include_str!("schema.sql"))?;
                tx.execute(
                    "INSERT INTO store_meta(instance_id,stream_epoch) VALUES (?1,?2)",
                    [id(), id()],
                )?;
                tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            }
            // Works, their workspace bindings and the project workspace policy.
            2 => tx.execute_batch(include_str!("works.sql"))?,
            3 => {
                tx.execute_batch(include_str!("trees.sql"))?;
                tx.execute_batch(include_str!("intake.sql"))?;
            }
            4 => tx.execute_batch(include_str!("collaboration.sql"))?,
            _ => bail!("missing migration to {version}"),
        }
    }
    let violations: i64 =
        tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })?;
    ensure!(violations == 0, "foreign key integrity check failed");
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn out_of_space_rolls_back_schema_and_version_together() {
        let mut db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "max_page_count", 2).unwrap();
        assert!(upgrade(&mut db).is_err());
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        db.pragma_update(None, "max_page_count", 10000).unwrap();
        upgrade(&mut db).unwrap();
    }
}
