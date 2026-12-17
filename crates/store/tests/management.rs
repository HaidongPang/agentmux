use agentmux_core::{Control, ErrorKind, Identity, Position, Project};
use agentmux_store::Store;
use rusqlite::Connection;
use serde_json::json;
use tempfile::tempdir;

fn project(id: &str, agent: &str, arg: &str) -> Project {
    serde_json::from_value(
        json!({"id":id,"name":"same name","root":std::fs::canonicalize("/tmp").unwrap(),
        "profiles":[{"id":"test","executable":"/usr/bin/true","argv":[arg]}],
        "agents":[{"id":agent,"name":"same name","profile_id":"test"}]}),
    )
    .unwrap()
}

#[tokio::test]
async fn acquires_one_lock_and_preserves_immutable_revisions() {
    let root = tempdir().unwrap();
    let dir = root.path().join("data");
    let store = Store::open(&dir).unwrap();
    assert!(Store::open(&dir).is_err());
    store
        .configure(vec![project("p", "a", "one"), project("q", "b", "one")])
        .await
        .unwrap();
    let launch = store.launch("p".into(), "a".into()).await.unwrap();
    let r = store
        .register_open(launch, "open".into(), Identity::owner())
        .await
        .unwrap();
    store
        .configure(vec![project("p", "a", "two")])
        .await
        .unwrap();
    assert_eq!(
        store.launch("p".into(), "a".into()).await.unwrap().revision,
        2
    );
    assert_eq!(
        store
            .session(r.session.clone())
            .await
            .unwrap()
            .launch
            .profile
            .argv,
        ["one"]
    );
    assert!(store.launch("q".into(), "a".into()).await.is_err());
    assert!(store.launch("q".into(), "b".into()).await.is_err());
    drop(store);
    let store = Store::open(&dir).unwrap();
    assert_eq!(
        store.list_projects(None).await.unwrap()["projects"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.session(r.session).await.unwrap().launch.revision, 1);
}

#[test]
fn rejects_foreign_or_future_database_without_rewriting_it() {
    for init in [
        "CREATE TABLE foreign_data(x);",
        "PRAGMA user_version=2027;",
        "PRAGMA user_version=1;",
    ] {
        let root = tempdir().unwrap();
        let dir = root.path().join("data");
        drop(Store::open(&dir).unwrap());
        let path = dir.join("agentmux.db");
        std::fs::remove_file(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(init)
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(Store::open(&dir).is_err());
        assert_eq!(before, std::fs::read(path).unwrap());
    }
}

#[tokio::test]
async fn request_keys_and_view_replacement_are_transactional() {
    let root = tempdir().unwrap();
    let store = Store::open(&root.path().join("data")).unwrap();
    store
        .configure(vec![project("p", "a", "one")])
        .await
        .unwrap();
    let owner = Identity::owner();
    let launch = store.launch("p".into(), "a".into()).await.unwrap();
    let (a, b) = tokio::join!(
        store.register_open(launch.clone(), "k".into(), owner.clone()),
        store.register_open(launch, "k".into(), owner.clone())
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_ne!(a.fresh, b.fresh);
    assert_eq!(a.operation, b.operation);
    let s = a.session;
    let c = "conn".to_string();
    store
        .attach(s.clone(), c.clone(), 2, json!({}))
        .await
        .unwrap();
    let attempt = store
        .claim(
            Some(a.operation.clone()),
            s.clone(),
            c.clone(),
            "session/new".into(),
            Some(("number".into(), "3".into())),
        )
        .await
        .unwrap();
    store
        .activate(
            s.clone(),
            c.clone(),
            "native".into(),
            2,
            Some((a.operation, attempt)),
        )
        .await
        .unwrap();
    let input = vec![json!({"type":"text","text":"one"})];
    let first = store
        .register_send(s.clone(), "key".into(), input.clone(), owner.clone())
        .await
        .unwrap();
    assert_eq!(
        store
            .register_send(s.clone(), "key".into(), input, owner.clone())
            .await
            .unwrap()
            .operation,
        first.operation
    );
    assert_eq!(
        store
            .register_send(s.clone(), "key".into(), vec![json!(2)], owner.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let old = store.snapshot(s.clone()).await.unwrap();
    store.start_replay(s.clone(), c.clone()).await.unwrap();
    for u in [
        json!({"sessionUpdate":"agent_message","messageId":"x","content":[]}),
        json!({"sessionUpdate":"replay_complete"}),
        json!({"sessionUpdate":"state_update","state":"idle"}),
    ] {
        store.observe(s.clone(), c.clone(), u, 2).await.unwrap();
    }
    let mid = store.snapshot(s.clone()).await.unwrap();
    assert_eq!(mid["entities"], json!([]));
    store.end_replay(s.clone(), c.clone(), true).await.unwrap();
    let page = store
        .events(
            s.clone(),
            Position::Cursor(serde_json::from_value(mid["cursor"].clone()).unwrap()),
            20,
        )
        .await
        .unwrap();
    assert_eq!(page.events.last().unwrap().kind, "view_replaced");
    let after = store.snapshot(s.clone()).await.unwrap();
    assert_ne!(old["viewGeneration"], after["viewGeneration"]);
    assert_eq!(after["entities"].as_array().unwrap().len(), 2);
    let incorrect = Control {
        connection_id: "different".into(),
        control_rev: after["controlRev"].as_i64().unwrap(),
    };
    assert_eq!(
        store
            .claim_control(s, "cancel", incorrect, owner, None)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
}

#[tokio::test]
async fn pairing_revocation_is_persistent() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join("data");
    let store = Store::open(&dir).unwrap();
    let device = store
        .issue("laptop".into(), "one-time-test-token")
        .await
        .unwrap();
    let id = device["deviceId"].as_str().unwrap().to_string();
    assert_eq!(
        store
            .authenticate("one-time-test-token")
            .await
            .unwrap()
            .credential_id
            .as_ref(),
        Some(&id)
    );
    store.revoke(id).await.unwrap();
    drop(store);
    assert!(
        Store::open(&dir)
            .unwrap()
            .authenticate("one-time-test-token")
            .await
            .is_err()
    );
    let db = Connection::open(dir.join("agentmux.db")).unwrap();
    assert_ne!(
        db.query_row("SELECT token_digest FROM owner_credentials", [], |r| r
            .get::<_, String>(
            0
        ))
        .unwrap(),
        "one-time-test-token"
    );
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        agentmux_store::SCHEMA_VERSION
    );
}

#[tokio::test]
async fn large_payload_survives_restart_and_detects_corruption() {
    let root = tempdir().unwrap();
    let dir = root.path().join("data");
    let store = Store::open(&dir).unwrap();
    store
        .configure(vec![project("p", "a", "one")])
        .await
        .unwrap();
    let session = store
        .register_open(
            store.launch("p".into(), "a".into()).await.unwrap(),
            "open".into(),
            Identity::owner(),
        )
        .await
        .unwrap();
    let text = "abcd".repeat(32000);
    store
        .finish(session.operation.clone(), "accepted", json!({"text":text}))
        .await
        .unwrap();
    drop(store);
    let store = Store::open(&dir).unwrap();
    assert_eq!(
        store.operation(session.operation.clone()).await.unwrap()["result"]["text"],
        text
    );
    let connection = Connection::open(dir.join("agentmux.db")).unwrap();
    let result_blob: String = connection
        .query_row(
            "SELECT result_body FROM operations WHERE id=?",
            [&session.operation],
            |r| r.get(0),
        )
        .unwrap();
    let external = dir.join("payloads").join(result_blob);
    std::fs::write(external, b"{}").unwrap();
    assert!(store.operation(session.operation).await.is_err());
}

#[tokio::test]
async fn stale_control_preserves_the_v1_queue_and_resume_requires_the_original_protocol() {
    let temp = tempdir().unwrap();
    let store = Store::open(&temp.path().join("data")).unwrap();
    store
        .configure(vec![project("p", "a", "one")])
        .await
        .unwrap();
    let owner = Identity::owner();
    let open = store
        .register_open(
            store.launch("p".into(), "a".into()).await.unwrap(),
            "open".into(),
            owner.clone(),
        )
        .await
        .unwrap();
    let session = open.session;
    let conn = "v1".to_owned();
    store
        .attach(session.clone(), conn.clone(), 1, json!({}))
        .await
        .unwrap();
    store
        .activate(session.clone(), conn.clone(), "native".into(), 1, None)
        .await
        .unwrap();
    let queued = store
        .register_send(
            session.clone(),
            "queued".into(),
            vec![json!({"type":"text","text":"queued"})],
            owner.clone(),
        )
        .await
        .unwrap();
    let target = Control {
        connection_id: conn.clone(),
        control_rev: store.session(session.clone()).await.unwrap().control_rev,
    };
    let stale = Control {
        control_rev: target.control_rev - 1,
        ..target.clone()
    };
    assert!(
        store
            .claim_control(session.clone(), "cancel", stale, owner.clone(), None)
            .await
            .is_err()
    );
    assert_eq!(
        store.operation(queued.operation.clone()).await.unwrap()["execution"]["state"],
        "queued"
    );
    store
        .claim_control(
            session.clone(),
            "cancel",
            target.clone(),
            owner.clone(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        store.operation(queued.operation).await.unwrap()["execution"]["state"],
        "cancelled"
    );
    assert!(
        store
            .claim_control(session.clone(), "cancel", target, owner, None)
            .await
            .is_err()
    );
    store
        .disconnect(Some(conn), "dropped".into(), false)
        .await
        .unwrap();
    assert!(
        store
            .attach(session.clone(), "v2".into(), 2, json!({}))
            .await
            .is_err()
    );
    assert!(store.session(session).await.unwrap().connection.is_none());
}
