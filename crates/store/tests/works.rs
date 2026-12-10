use agentmux_core::{ErrorKind, Identity, Project, WorkspaceGrant, WorkspaceMode};
use agentmux_store::{NewWork, SCHEMA_VERSION, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
};
use tempfile::{TempDir, tempdir};

struct Fixture {
    _temp: TempDir,
    base: PathBuf,
    data: PathBuf,
    root: PathBuf,
    managed: PathBuf,
    store: Store,
}
fn project(root: &Path, managed: Option<&Path>) -> Project {
    serde_json::from_value(json!({
        "id":"p","name":"demo","root":root,
        "profiles":[{"id":"test","executable":"/usr/bin/true"}],
        "agents":[{"id":"a","name":"reviewer","profile_id":"test"}],
        "workspace":{"managed_root":managed},
    }))
    .unwrap()
}
async fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (root, managed, data) = (
        base.join("project"),
        base.join("managed"),
        base.join("data"),
    );
    fs::create_dir(&root).unwrap();
    fs::create_dir(&managed).unwrap();
    let store = Store::open(&data).unwrap();
    store
        .configure(vec![project(&root, Some(&managed))])
        .await
        .unwrap();
    Fixture {
        _temp: temp,
        base,
        data,
        root,
        managed,
        store,
    }
}
async fn work(
    store: &Store,
    id: &str,
    directory: &Path,
    mode: WorkspaceMode,
    key: &str,
    text: Option<&str>,
) -> NewWork {
    let mut launch = store.launch("p".into(), "a".into()).await.unwrap();
    launch.directory = directory.into();
    launch.workspace = Some(WorkspaceGrant {
        work_id: id.into(),
        mode,
    });
    let content = text.map(|text| vec![json!({"type":"text","text":text})]);
    NewWork {
        id: id.into(),
        launch,
        key: key.into(),
        params: json!({"projectId":"p","agentId":"a","workspace":{"mode":mode},"content":content}),
        content,
        retention_ms: 0,
        actor: Identity::owner(),
    }
}
/// The record a provider writes for a directory it prepared for one Work.
fn owner(fixture: &Fixture, path: &Path) -> Value {
    let found = fs::metadata(path).unwrap();
    json!({"provider":"git-worktree","root":fixture.managed,"branch":"agentmux/work-test",
        "baseCommit":"0000","device":found.dev(),"inode":found.ino()})
}
async fn member(store: &Store, id: &str) -> (String, String, String) {
    let snapshot = store.work(id.into()).await.unwrap();
    let text = |pointer: &str| {
        snapshot
            .pointer(pointer)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    };
    (
        text("/member/sessionId"),
        text("/member/open/operationId"),
        text("/initialInput/submissionId"),
    )
}

#[tokio::test]
async fn existing_work_registers_its_member_once_and_survives_restart() {
    let f = fixture().await;
    let checkout = f.root.join("checkout");
    fs::create_dir(&checkout).unwrap();
    let new = work(
        &f.store,
        "w1",
        &checkout,
        WorkspaceMode::Existing,
        "k",
        Some("Review my changes"),
    )
    .await;
    let params = new.params.clone();
    let first = f.store.register_work(new).await.unwrap();
    assert!(first.fresh);
    let (session, open) = first.member.clone().unwrap();
    let snapshot = f.store.work("w1".into()).await.unwrap();
    assert_eq!(snapshot["workId"], "w1");
    assert_eq!(snapshot["state"], "active");
    assert_eq!(snapshot["workspace"]["mode"], "existing");
    assert_eq!(snapshot["workspace"]["state"], "ready");
    assert_eq!(snapshot["workspace"]["path"], json!(checkout));
    assert_eq!(snapshot["workspace"]["cleanup"], Value::Null);
    assert_eq!(snapshot["member"]["agentId"], "a");
    assert_eq!(snapshot["member"]["sessionId"], json!(session));
    assert_eq!(snapshot["member"]["lifecycle"], "opening");
    assert_eq!(snapshot["member"]["open"]["operationId"], json!(open));
    assert_eq!(snapshot["member"]["open"]["status"], "registered");
    assert_eq!(snapshot["initialInput"]["status"], "registered");
    // The Work, its session and its submission are three separate identities.
    let submission = snapshot["initialInput"]["submissionId"].as_str().unwrap();
    assert!(session != "w1" && open != "w1" && submission != open && submission != session);
    let stored = f.store.session(session.clone()).await.unwrap();
    assert_eq!(stored.launch.directory, checkout);
    assert_eq!(
        stored.launch.workspace,
        Some(WorkspaceGrant {
            work_id: "w1".into(),
            mode: WorkspaceMode::Existing
        })
    );
    f.store.authorize_launch(stored.launch).await.unwrap();

    // An identical retry observes the original Work and registers nothing new.
    let mut retry = work(
        &f.store,
        "w2",
        &checkout,
        WorkspaceMode::Existing,
        "k",
        Some("Review my changes"),
    )
    .await;
    retry.params = params.clone();
    let second = f.store.register_work(retry).await.unwrap();
    assert!(!second.fresh && second.work == "w1" && second.member.is_none());
    assert_eq!(
        f.store
            .existing_work("p".into(), "k".into(), params.clone())
            .await
            .unwrap()
            .unwrap(),
        snapshot
    );
    assert_eq!(
        f.store.sessions(Some("p".into())).await.unwrap()["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let registered = f.store.registered(None).await.unwrap();
    assert_eq!(
        registered
            .iter()
            .map(|op| op["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["open", "send"]
    );
    assert_eq!(
        registered[1]["input"]["content"][0]["text"],
        "Review my changes"
    );

    // The same key with other arguments is refused before and inside the transaction.
    let changed = work(
        &f.store,
        "w3",
        &checkout,
        WorkspaceMode::Existing,
        "k",
        Some("Something else"),
    )
    .await;
    assert_eq!(
        f.store
            .existing_work("p".into(), "k".into(), changed.params.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(
        f.store.register_work(changed).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert!(
        f.store
            .existing_work("p".into(), "other".into(), params)
            .await
            .unwrap()
            .is_none()
    );

    let Fixture { store, data, .. } = f;
    drop(store);
    let store = Store::open(&data).unwrap();
    assert_eq!(store.work("w1".into()).await.unwrap(), snapshot);
    assert_eq!(
        store.work("missing".into()).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn initial_input_follows_the_member_through_activation() {
    let f = fixture().await;
    for (id, version) in [("v2", 2u8), ("v1", 1u8)] {
        let new = work(
            &f.store,
            id,
            &f.root,
            WorkspaceMode::Existing,
            id,
            Some("hello"),
        )
        .await;
        f.store.register_work(new).await.unwrap();
        let (session, open, input) = member(&f.store, id).await;
        let conn = format!("conn-{id}");
        f.store
            .attach(session.clone(), conn.clone(), version, json!({}))
            .await
            .unwrap();
        let attempt = f
            .store
            .claim(
                Some(open.clone()),
                session.clone(),
                conn.clone(),
                "session/new".into(),
                Some(("number".into(), "1".into())),
            )
            .await
            .unwrap();
        // The input is not dispatched while the member is still opening.
        assert_eq!(
            f.store.operation(input.clone()).await.unwrap()["status"],
            "registered"
        );
        f.store
            .activate(
                session.clone(),
                conn.clone(),
                format!("native-{id}"),
                version,
                Some((open, attempt)),
            )
            .await
            .unwrap();
        let waiting = f.store.registered(Some(session.clone())).await.unwrap();
        if version == 2 {
            // A v2 member receives the registered submission through the normal prompt path.
            assert_eq!(waiting.len(), 1);
            assert_eq!(waiting[0]["id"], json!(input));
            assert_eq!(waiting[0]["key"], json!(id));
            let attempt = f
                .store
                .claim(
                    Some(input.clone()),
                    session.clone(),
                    conn.clone(),
                    "session/prompt".into(),
                    Some(("number".into(), "2".into())),
                )
                .await
                .unwrap();
            f.store
                .settle_operation(
                    input.clone(),
                    attempt,
                    "replied",
                    "accepted",
                    json!({"messageId":"m1"}),
                )
                .await
                .unwrap();
            let snapshot = f.store.work(id.into()).await.unwrap();
            assert_eq!(snapshot["initialInput"]["status"], "accepted");
            assert_eq!(snapshot["initialInput"]["messageId"], "m1");
            assert_eq!(snapshot["member"]["lifecycle"], "active");
            assert_eq!(snapshot["member"]["open"]["status"], "accepted");
        } else {
            // A v1 member has no prompt idempotency, so the input joins its ordered queue.
            assert!(waiting.is_empty());
            let snapshot = f.store.work(id.into()).await.unwrap();
            assert_eq!(snapshot["initialInput"]["status"], "accepted");
            assert!(snapshot["initialInput"]["messageId"].is_string());
            assert_eq!(snapshot["initialInput"]["execution"]["state"], "queued");
            let head = f
                .store
                .take_legacy(session.clone(), conn.clone(), "2".into())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(head.content, vec![json!({"type":"text","text":"hello"})]);
            assert!(
                f.store
                    .take_legacy(session, conn, "3".into())
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[tokio::test]
async fn closing_a_work_cancels_only_unclaimed_deliveries() {
    let f = fixture().await;
    let closer = Identity {
        actor: "local_owner".into(),
        credential_id: None,
    };
    for id in ["idle", "opening", "prompting"] {
        let new = work(
            &f.store,
            id,
            &f.root,
            WorkspaceMode::Existing,
            id,
            Some("go"),
        )
        .await;
        f.store.register_work(new).await.unwrap();
    }

    // Nothing was claimed: the open and the input both end with the Work.
    let (session, open, input) = member(&f.store, "idle").await;
    let closed = f
        .store
        .close_work("idle".into(), closer.clone())
        .await
        .unwrap();
    assert_eq!(closed["state"], "closed");
    assert_eq!(closed["closedBy"]["actor"], "local_owner");
    assert_eq!(closed["workspace"]["state"], "ready");
    assert_eq!(closed["workspace"]["cleanup"]["state"], "retained");
    assert_eq!(closed["workspace"]["cleanup"]["reason"], "user_owned");
    assert_eq!(closed["member"]["open"]["status"], "cancelled_before_send");
    assert_eq!(closed["member"]["lifecycle"], "disconnected");
    assert_eq!(closed["initialInput"]["status"], "cancelled_before_send");
    assert_eq!(
        closed["initialInput"]["reason"],
        "work closed before dispatch"
    );
    assert_eq!(
        f.store.operation(open.clone()).await.unwrap()["status"],
        "cancelled_before_send"
    );
    // A cancelled open can no longer be claimed by a connection.
    f.store
        .attach(session.clone(), "late".into(), 2, json!({}))
        .await
        .unwrap();
    assert_eq!(
        f.store
            .claim(
                Some(open),
                session,
                "late".into(),
                "session/new".into(),
                None
            )
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(
        f.store.operation(input).await.unwrap()["status"],
        "cancelled_before_send"
    );
    let again = f
        .store
        .close_work(
            "idle".into(),
            Identity {
                actor: "someone_else".into(),
                credential_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(again["closedAt"], closed["closedAt"]);
    assert_eq!(again["closedBy"], closed["closedBy"]);

    // A claimed open keeps its own outcome. Only the waiting input is cancelled.
    let (session, open, input) = member(&f.store, "opening").await;
    f.store
        .attach(session.clone(), "c1".into(), 2, json!({}))
        .await
        .unwrap();
    let attempt = f
        .store
        .claim(
            Some(open.clone()),
            session.clone(),
            "c1".into(),
            "session/new".into(),
            Some(("number".into(), "1".into())),
        )
        .await
        .unwrap();
    let closed = f
        .store
        .close_work("opening".into(), closer.clone())
        .await
        .unwrap();
    assert_eq!(closed["member"]["open"]["status"], "dispatching");
    assert_eq!(closed["initialInput"]["status"], "cancelled_before_send");
    f.store
        .activate(
            session.clone(),
            "c1".into(),
            "native-1".into(),
            2,
            Some((open, attempt)),
        )
        .await
        .unwrap();
    assert!(f.store.registered(Some(session)).await.unwrap().is_empty());
    let settled = f.store.work("opening".into()).await.unwrap();
    assert_eq!(settled["member"]["open"]["status"], "accepted");
    assert_eq!(settled["member"]["lifecycle"], "active");
    assert_eq!(
        f.store.operation(input).await.unwrap()["status"],
        "cancelled_before_send"
    );

    // A claimed input is in flight and keeps the evidence of its own delivery.
    let (session, open, input) = member(&f.store, "prompting").await;
    f.store
        .attach(session.clone(), "c2".into(), 2, json!({}))
        .await
        .unwrap();
    let attempt = f
        .store
        .claim(
            Some(open.clone()),
            session.clone(),
            "c2".into(),
            "session/new".into(),
            Some(("number".into(), "1".into())),
        )
        .await
        .unwrap();
    f.store
        .activate(
            session.clone(),
            "c2".into(),
            "native-2".into(),
            2,
            Some((open, attempt)),
        )
        .await
        .unwrap();
    let attempt = f
        .store
        .claim(
            Some(input.clone()),
            session,
            "c2".into(),
            "session/prompt".into(),
            Some(("number".into(), "2".into())),
        )
        .await
        .unwrap();
    let closed = f
        .store
        .close_work("prompting".into(), closer.clone())
        .await
        .unwrap();
    assert_eq!(closed["initialInput"]["status"], "dispatching");
    f.store
        .settle_operation(
            input,
            attempt,
            "replied",
            "accepted",
            json!({"messageId":"m"}),
        )
        .await
        .unwrap();
    let settled = f.store.work("prompting".into()).await.unwrap();
    assert_eq!(settled["state"], "closed");
    assert_eq!(settled["initialInput"]["status"], "accepted");
    assert_eq!(settled["initialInput"]["messageId"], "m");

    assert_eq!(
        f.store
            .close_work("missing".into(), closer)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    // An identical creation retry after closure still observes the closed Work.
    let retry = work(
        &f.store,
        "other",
        &f.root,
        WorkspaceMode::Existing,
        "idle",
        Some("go"),
    )
    .await;
    let replay = f.store.register_work(retry).await.unwrap();
    assert!(!replay.fresh && replay.work == "idle");
}

#[tokio::test]
async fn managed_work_binds_one_member_to_its_own_directory() {
    let f = fixture().await;
    let paths = ["m1", "m2"].map(|id| f.managed.join(id));
    for (id, path) in ["m1", "m2"].into_iter().zip(&paths) {
        let new = work(&f.store, id, path, WorkspaceMode::Managed, id, Some("go")).await;
        let reserved = f.store.register_work(new).await.unwrap();
        assert!(reserved.fresh && reserved.member.is_none());
        let snapshot = f.store.work(id.into()).await.unwrap();
        assert_eq!(snapshot["workspace"]["mode"], "managed");
        assert_eq!(snapshot["workspace"]["state"], "reserved");
        assert_eq!(snapshot["workspace"]["path"], Value::Null);
        assert_eq!(snapshot["workspace"]["reservedPath"], json!(path));
        assert_eq!(snapshot["member"]["sessionId"], Value::Null);
        assert_eq!(snapshot["initialInput"]["status"], "waiting_for_workspace");
    }
    // One reservation belongs to one Work.
    let duplicate = work(
        &f.store,
        "m3",
        &paths[0],
        WorkspaceMode::Managed,
        "m3",
        None,
    )
    .await;
    assert!(f.store.register_work(duplicate).await.is_err());

    let mut launch = f.store.launch("p".into(), "a".into()).await.unwrap();
    launch.directory = paths[0].clone();
    launch.workspace = Some(WorkspaceGrant {
        work_id: "m1".into(),
        mode: WorkspaceMode::Managed,
    });
    fs::create_dir(&paths[0]).unwrap();
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let mut elsewhere = launch.clone();
    elsewhere.directory = paths[1].clone();
    assert_eq!(
        f.store
            .bind_work("m1".into(), elsewhere, owner(&f, &paths[0]))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let (session, open) = f
        .store
        .bind_work("m1".into(), launch.clone(), owner(&f, &paths[0]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        f.store
            .bind_work("m1".into(), launch.clone(), owner(&f, &paths[0]))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let snapshot = f.store.work("m1".into()).await.unwrap();
    assert_eq!(snapshot["workspace"]["state"], "ready");
    assert_eq!(snapshot["workspace"]["path"], json!(paths[0]));
    assert_eq!(snapshot["workspace"]["managed"]["provider"], "git-worktree");
    assert_eq!(snapshot["member"]["sessionId"], json!(session));
    assert_eq!(snapshot["member"]["open"]["operationId"], json!(open));
    assert_eq!(snapshot["initialInput"]["status"], "registered");
    let stored = f.store.session(session).await.unwrap();
    assert_eq!(stored.launch.directory, paths[0]);
    f.store.authorize_launch(stored.launch).await.unwrap();

    // The grant names one Work and one directory.
    let mut foreign = launch.clone();
    foreign.workspace = Some(WorkspaceGrant {
        work_id: "m2".into(),
        mode: WorkspaceMode::Managed,
    });
    assert!(f.store.authorize_launch(foreign).await.is_err());
    let mut unknown = launch.clone();
    unknown.workspace = Some(WorkspaceGrant {
        work_id: "nobody".into(),
        mode: WorkspaceMode::Managed,
    });
    assert_eq!(
        f.store.authorize_launch(unknown).await.unwrap_err().kind,
        ErrorKind::Forbidden
    );

    // A replaced directory is not the one this Work provisioned.
    let aside = f.base.join("aside");
    fs::rename(&paths[0], &aside).unwrap();
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unavailable
    );
    fs::create_dir(&paths[0]).unwrap();
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    fs::remove_dir(&paths[0]).unwrap();
    symlink(&aside, &paths[0]).unwrap();
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Forbidden
    );
    fs::remove_file(&paths[0]).unwrap();
    fs::rename(&aside, &paths[0]).unwrap();
    f.store.authorize_launch(launch.clone()).await.unwrap();

    // The grant follows the project's current managed root.
    let other = f.base.join("other-managed");
    fs::create_dir(&other).unwrap();
    for managed in [None, Some(other.as_path())] {
        f.store
            .configure(vec![project(&f.root, managed)])
            .await
            .unwrap();
        assert_eq!(
            f.store
                .authorize_launch(launch.clone())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Forbidden
        );
    }
    f.store
        .configure(vec![project(&f.root, Some(&f.managed))])
        .await
        .unwrap();
    f.store.authorize_launch(launch).await.unwrap();
    let catalog = f.store.list_projects(None).await.unwrap();
    assert_eq!(
        catalog["projects"][0]["workspace"],
        json!({"defaultMode":"existing","modes":["existing","managed"]})
    );
}

#[tokio::test]
async fn existing_grant_covers_the_recorded_directory_inside_the_project() {
    let f = fixture().await;
    let inside = f.root.join("inside");
    let outside = f.base.join("outside");
    fs::create_dir(&inside).unwrap();
    fs::create_dir(&outside).unwrap();
    let new = work(&f.store, "w", &inside, WorkspaceMode::Existing, "w", None).await;
    let launch = new.launch.clone();
    // Before the Work exists, its grant authorizes nothing.
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Forbidden
    );
    f.store.register_work(new).await.unwrap();
    f.store.authorize_launch(launch.clone()).await.unwrap();
    let check = |directory: &Path, id: &str, mode: WorkspaceMode| {
        let mut launch = launch.clone();
        launch.directory = directory.into();
        launch.workspace = Some(WorkspaceGrant {
            work_id: id.into(),
            mode,
        });
        f.store.authorize_launch(launch)
    };
    // The grant names one Work, one mode and the one directory recorded with it.
    for (directory, id, mode) in [
        (&f.root, "w", WorkspaceMode::Existing),
        (&outside, "w", WorkspaceMode::Existing),
        (&inside, "other", WorkspaceMode::Existing),
        (&inside, "w", WorkspaceMode::Managed),
    ] {
        assert_eq!(
            check(directory, id, mode).await.unwrap_err().kind,
            ErrorKind::Forbidden,
            "{} {id} {mode:?}",
            directory.display()
        );
    }
    // A directory that moved is reported. It is not followed to its new place.
    let aside = f.root.join("aside");
    fs::rename(&inside, &aside).unwrap();
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unavailable
    );
    for target in [&aside, &outside] {
        symlink(target, &inside).unwrap();
        assert_eq!(
            f.store
                .authorize_launch(launch.clone())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Forbidden,
            "{}",
            target.display()
        );
        fs::remove_file(&inside).unwrap();
    }
    fs::rename(&aside, &inside).unwrap();
    f.store.authorize_launch(launch.clone()).await.unwrap();
    // The directory answers to the project root the daemon holds now.
    f.store
        .configure(vec![project(&outside, None)])
        .await
        .unwrap();
    assert_eq!(
        f.store
            .authorize_launch(launch.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Forbidden
    );
    f.store
        .configure(vec![project(&f.root, None)])
        .await
        .unwrap();
    f.store.authorize_launch(launch).await.unwrap();
    // A session opened directly keeps the project root as its boundary.
    let mut direct = f.store.launch("p".into(), "a".into()).await.unwrap();
    f.store.authorize_launch(direct.clone()).await.unwrap();
    direct.directory = outside;
    assert_eq!(
        f.store.authorize_launch(direct).await.unwrap_err().kind,
        ErrorKind::Forbidden
    );
    let catalog = f.store.list_projects(None).await.unwrap();
    assert_eq!(
        catalog["projects"][0]["workspace"]["modes"],
        json!(["existing"])
    );
    let (root, policy) = f.store.workspace_policy("p".into()).await.unwrap();
    assert_eq!(root, f.root);
    assert!(policy.managed_root.is_none() && policy.default_mode.is_none());
    assert_eq!(
        f.store
            .workspace_policy("missing".into())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

/// A process whose exit nobody observed may still run in the checkout. No later
/// launch, connection or restart turns that into evidence of its exit.
#[tokio::test]
async fn an_unobserved_backend_exit_is_never_forgotten() {
    let f = fixture().await;
    let path = f.managed.join("m1");
    let new = work(&f.store, "m1", &path, WorkspaceMode::Managed, "m1", None).await;
    let launch = new.launch.clone();
    f.store.register_work(new).await.unwrap();
    fs::create_dir(&path).unwrap();
    let (session, _) = f
        .store
        .bind_work("m1".into(), launch, owner(&f, &path))
        .await
        .unwrap()
        .unwrap();
    // The daemon dies after the process started and before it connected.
    f.store.launching(session.clone()).await.unwrap();
    f.store
        .close_work("m1".into(), Identity::owner())
        .await
        .unwrap();
    let Fixture { store, data, .. } = f;
    drop(store);
    let store = Store::open(&data).unwrap();
    store
        .disconnect(None, "daemon restarted".into(), false)
        .await
        .unwrap();
    store.recover_works().await.unwrap();
    let target = store.cleanup_target("m1".into()).await.unwrap().unwrap();
    assert!(!target.in_use && !target.exit_observed);

    // A later launch that connects and exits in view says nothing about the first process.
    for conn in ["c1", "c2"] {
        store.launching(session.clone()).await.unwrap();
        store
            .attach(session.clone(), conn.into(), 2, json!({}))
            .await
            .unwrap();
        let target = store.cleanup_target("m1".into()).await.unwrap().unwrap();
        assert!(target.in_use && !target.exit_observed);
        store
            .disconnect(Some(conn.into()), "exited".into(), true)
            .await
            .unwrap();
        let target = store.cleanup_target("m1".into()).await.unwrap().unwrap();
        assert!(!target.in_use && !target.exit_observed);
    }
    store.released(session.clone()).await.unwrap();
    drop(store);
    let store = Store::open(&data).unwrap();
    let target = store.cleanup_target("m1".into()).await.unwrap().unwrap();
    assert!(!target.in_use && !target.exit_observed);
    // A session opened directly has no Work, and its launches record nothing.
    store.launching("no-such-session".into()).await.unwrap();
    store.released("no-such-session".into()).await.unwrap();
}

#[tokio::test]
async fn managed_cleanup_waits_for_release_evidence() {
    let f = fixture().await;
    let owner_id = Identity::owner();
    let path = f.managed.join("m1");
    let new = work(&f.store, "m1", &path, WorkspaceMode::Managed, "m1", None).await;
    let launch = new.launch.clone();
    f.store.register_work(new).await.unwrap();
    fs::create_dir(&path).unwrap();
    let (session, _) = f
        .store
        .bind_work("m1".into(), launch.clone(), owner(&f, &path))
        .await
        .unwrap()
        .unwrap();
    // An open Work is not a cleanup candidate.
    assert!(f.store.cleanup_target("m1".into()).await.unwrap().is_none());
    assert!(
        !f.store
            .record_cleanup("m1".into(), "removing", "verified".into(), json!({}))
            .await
            .unwrap()
    );
    // The launch is on record before a process starts, and long before a connection exists.
    f.store.launching(session.clone()).await.unwrap();
    let closed = f
        .store
        .close_work("m1".into(), owner_id.clone())
        .await
        .unwrap();
    assert_eq!(closed["workspace"]["cleanup"]["state"], "pending");
    assert_eq!(closed["workspace"]["cleanup"]["reason"], "awaiting_release");
    assert_eq!(closed["workspace"]["path"], json!(path));
    let target = f.store.cleanup_target("m1".into()).await.unwrap().unwrap();
    assert!(!target.in_use && !target.exit_observed);
    assert_eq!(target.path, path);
    assert_eq!(target.session.as_deref(), Some(session.as_str()));
    assert_eq!(target.owner.unwrap()["root"], json!(f.managed));
    // A launch that failed before it connected was seen to exit.
    f.store.released(session.clone()).await.unwrap();
    let target = f.store.cleanup_target("m1".into()).await.unwrap().unwrap();
    assert!(!target.in_use && target.exit_observed);

    // The next launch connects. Its observed exit releases the directory.
    f.store.launching(session.clone()).await.unwrap();
    f.store
        .attach(session.clone(), "c1".into(), 2, json!({}))
        .await
        .unwrap();
    let target = f.store.cleanup_target("m1".into()).await.unwrap().unwrap();
    assert!(target.in_use && !target.exit_observed);
    f.store
        .disconnect(Some("c1".into()), "exited".into(), true)
        .await
        .unwrap();
    let target = f.store.cleanup_target("m1".into()).await.unwrap().unwrap();
    assert!(!target.in_use && target.exit_observed);
    assert_eq!(f.store.cleanup_due().await.unwrap(), ["m1"]);

    // The removal intent is recorded first and ends the grant.
    assert!(
        f.store
            .record_cleanup(
                "m1".into(),
                "removing",
                "verified".into(),
                json!({"clean":true})
            )
            .await
            .unwrap()
    );
    assert_eq!(
        f.store.authorize_launch(launch).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(f.store.cleanup_due().await.unwrap(), ["m1"]);
    assert!(
        f.store
            .record_cleanup("m1".into(), "removed", "clean".into(), json!({"path":path}))
            .await
            .unwrap()
    );
    let removed = f.store.work("m1".into()).await.unwrap();
    assert_eq!(removed["workspace"]["state"], "removed");
    assert_eq!(removed["workspace"]["path"], Value::Null);
    assert_eq!(removed["workspace"]["cleanup"]["state"], "removed");
    assert_eq!(
        removed["workspace"]["cleanup"]["evidence"]["path"],
        json!(path)
    );
    assert!(f.store.cleanup_target("m1".into()).await.unwrap().is_none());
    assert!(f.store.cleanup_due().await.unwrap().is_empty());
    assert!(
        !f.store
            .record_cleanup("m1".into(), "blocked", "dirty".into(), json!({}))
            .await
            .unwrap()
    );

    // A Work that never bound a backend has nothing to wait for, apart from its retention.
    let path = f.managed.join("m2");
    let mut new = work(&f.store, "m2", &path, WorkspaceMode::Managed, "m2", None).await;
    new.retention_ms = 3_600_000;
    let launch = new.launch.clone();
    f.store.register_work(new).await.unwrap();
    fs::create_dir(&path).unwrap();
    f.store
        .bind_work("m2".into(), launch, owner(&f, &path))
        .await
        .unwrap();
    let closed = f.store.close_work("m2".into(), owner_id).await.unwrap();
    assert_eq!(closed["workspace"]["retentionSeconds"], 3600);
    let target = f.store.cleanup_target("m2".into()).await.unwrap().unwrap();
    assert!(!target.in_use && target.exit_observed);
    assert_eq!(
        target.due_at,
        closed["closedAt"].as_i64().unwrap() + 3_600_000
    );
    assert!(f.store.cleanup_due().await.unwrap().is_empty());
    // A blocked decision stays visible and is not retried by the periodic pass.
    assert!(
        f.store
            .record_cleanup(
                "m2".into(),
                "blocked",
                "dirty".into(),
                json!({"changes":["?? note"]})
            )
            .await
            .unwrap()
    );
    let blocked = f.store.work("m2".into()).await.unwrap();
    assert_eq!(blocked["workspace"]["state"], "ready");
    assert_eq!(blocked["workspace"]["cleanup"]["state"], "blocked");
    assert_eq!(blocked["workspace"]["cleanup"]["reason"], "dirty");
    assert_eq!(
        f.store
            .cleanup_target("m2".into())
            .await
            .unwrap()
            .unwrap()
            .state,
        "blocked"
    );
}

#[tokio::test]
async fn restart_reports_interrupted_provisioning_and_stranded_input() {
    let f = fixture().await;
    let path = f.managed.join("m1");
    let reserved = work(
        &f.store,
        "m1",
        &path,
        WorkspaceMode::Managed,
        "m1",
        Some("go"),
    )
    .await;
    let launch = reserved.launch.clone();
    f.store.register_work(reserved).await.unwrap();
    for id in ["lost", "refused"] {
        let new = work(
            &f.store,
            id,
            &f.root,
            WorkspaceMode::Existing,
            id,
            Some("go"),
        )
        .await;
        f.store.register_work(new).await.unwrap();
    }
    let (session, open, lost_input) = member(&f.store, "lost").await;
    f.store
        .attach(session.clone(), "c1".into(), 2, json!({}))
        .await
        .unwrap();
    f.store
        .claim(
            Some(open),
            session,
            "c1".into(),
            "session/new".into(),
            Some(("number".into(), "1".into())),
        )
        .await
        .unwrap();
    let (session, open, refused_input) = member(&f.store, "refused").await;
    f.store
        .fail_open(session, open, "rejected", "agent refused".into())
        .await
        .unwrap();
    let refused = f.store.work("refused".into()).await.unwrap();
    assert_eq!(refused["member"]["open"]["status"], "rejected");
    assert_eq!(refused["member"]["open"]["reason"], "agent refused");
    assert_eq!(refused["initialInput"]["status"], "cancelled_before_send");
    assert_eq!(
        refused["initialInput"]["reason"],
        "member session did not open"
    );
    assert_eq!(
        f.store.operation(refused_input).await.unwrap()["status"],
        "cancelled_before_send"
    );

    let Fixture {
        store,
        data,
        managed,
        ..
    } = f;
    drop(store);
    let store = Store::open(&data).unwrap();
    store
        .disconnect(None, "daemon restarted".into(), false)
        .await
        .unwrap();
    store.recover_works().await.unwrap();
    // The directory may or may not exist, so the reservation is neither adopted nor repeated.
    let interrupted = store.work("m1".into()).await.unwrap();
    assert_eq!(interrupted["workspace"]["state"], "unknown");
    assert_eq!(interrupted["workspace"]["path"], Value::Null);
    assert_eq!(interrupted["workspace"]["reservedPath"], json!(path));
    assert_eq!(
        interrupted["workspace"]["reason"],
        "provisioning was interrupted by a daemon restart"
    );
    assert_eq!(interrupted["member"]["sessionId"], Value::Null);
    assert_eq!(
        interrupted["initialInput"]["status"],
        "cancelled_before_send"
    );
    fs::create_dir(&path).unwrap();
    let found = fs::metadata(&path).unwrap();
    let record = json!({"root":managed,"device":found.dev(),"inode":found.ino()});
    assert_eq!(
        store
            .bind_work("m1".into(), launch, record)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    // An open whose reply was lost cannot carry the input any more.
    let lost = store.work("lost".into()).await.unwrap();
    assert_eq!(lost["member"]["open"]["status"], "unknown");
    assert_eq!(lost["initialInput"]["status"], "cancelled_before_send");
    assert_eq!(
        store.operation(lost_input).await.unwrap()["status"],
        "cancelled_before_send"
    );
    assert!(
        store
            .registered(None)
            .await
            .unwrap()
            .iter()
            .all(|op| op["kind"] != "send")
    );
}

#[tokio::test]
async fn upgrades_a_version_1_database_in_place() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join("data");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("agentmux.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../src/schema.sql")).unwrap();
    db.execute_batch(
        "INSERT INTO store_meta(instance_id, stream_epoch) VALUES ('instance', 'epoch');
         INSERT INTO projects(id, name, root_realpath, policy_json, created_at)
         VALUES ('old', 'before works', '/srv/old', '\"default\"', 1);
         PRAGMA application_id=0x414d5558;
         PRAGMA user_version=1;",
    )
    .unwrap();
    drop(db);
    let store = Store::open(&dir).unwrap();
    let (root, policy) = store.workspace_policy("old".into()).await.unwrap();
    assert_eq!(root, Path::new("/srv/old"));
    assert_eq!(policy, Default::default());
    assert_eq!(
        store.list_projects(None).await.unwrap()["projects"][0]["workspace"],
        json!({"defaultMode":"existing","modes":["existing"]})
    );
    drop(store);
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    assert_eq!(SCHEMA_VERSION, 4);
    let (instance, works): (String, i64) = db
        .query_row(
            "SELECT (SELECT instance_id FROM store_meta), (SELECT count(*) FROM works)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((instance.as_str(), works), ("instance", 0));
    drop(db);
    // A current database missing a required table is refused.
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE work_nodes;")
        .unwrap();
    drop(db);
    assert!(Store::open(&dir).is_err());
}
