//! Work acceptance that runs inside the test process. The application, its REST
//! router and its MCP server are the real ones. The agent is the fixture ACP
//! peer, and the repository, checkouts and database are real files in a scratch directory.
use crate::{
    bootstrap::daemon as http,
    config::{DaemonConfig, Paths},
    contract::*,
};
use agentmux_client::{config::secret, mcp::McpServer};
use agentmux_core::{
    ErrorKind, Identity, Project, Result, WorkspaceGrant, WorkspaceMode, WorkspacePolicy,
};
use agentmux_drivers::acp::AcpConnector;
use agentmux_server::Application;
use agentmux_store::{NewWork, Store};
use rmcp::ServiceExt;
use serde_json::{Value, json};
use std::{
    fs,
    future::Future,
    io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream},
    sync::mpsc,
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("agentmux-work-{}", agentmux_core::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "AgentMux Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "AgentMux Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// An agent that starts, reports where it runs and never answers `initialize`.
const STALLED: &str = "import json, os, sys, time
with open(sys.argv[1] + '.tmp', 'w') as marker:
    json.dump([os.getpid(), os.getcwd()], marker)
os.replace(sys.argv[1] + '.tmp', sys.argv[1])
time.sleep(600)
";

#[derive(Clone)]
struct TestApp {
    app: Application,
    store: Store,
}

impl std::ops::Deref for TestApp {
    type Target = Application;

    fn deref(&self) -> &Self::Target {
        &self.app
    }
}

/// One daemon host: a Git project with a managed root, a plain directory
/// project and the log every fixture agent appends to.
struct World {
    scratch: Scratch,
    demo: PathBuf,
    managed: PathBuf,
    plain: PathBuf,
    log: PathBuf,
}
impl World {
    fn new() -> Self {
        let scratch = Scratch::new();
        let base = scratch.0.clone();
        let [demo, managed, plain] = ["demo", "managed", "plain"].map(|name| base.join(name));
        for directory in [&demo, &managed, &plain] {
            fs::create_dir(directory).unwrap();
        }
        for name in ["managed-plain", "managed-slow"] {
            fs::create_dir(base.join(name)).unwrap();
        }
        git(&demo, &["init", "-q"]);
        fs::write(demo.join("README.md"), "demo\n").unwrap();
        git(&demo, &["add", "README.md"]);
        git(&demo, &["commit", "-q", "-m", "initial"]);
        Self {
            log: base.join("agent.jsonl"),
            scratch,
            demo,
            managed,
            plain,
        }
    }
    fn base(&self) -> &Path {
        &self.scratch.0
    }
    /// Where the stalled agent reports its process ID and working directory.
    fn stalled(&self) -> PathBuf {
        self.base().join("stalled.json")
    }
    fn projects(&self, managed: &Path) -> Vec<Project> {
        let peer = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agent.py");
        let profiles = json!([
            {"id":"v2","executable":"python3","argv":[peer,"2",self.log]},
            {"id":"v1","executable":"python3","argv":[peer,"1",self.log]},
            {"id":"stalled","executable":"python3","argv":["-c",STALLED,self.stalled()]},
            {"id":"broken","executable":"python3","argv":["-c","raise SystemExit(3)"]},
        ]);
        let agent = |id: &str, profile: &str| json!({"id":id,"name":id,"profile_id":profile});
        serde_json::from_value(json!([
            {"id":"demo","name":"Demo","root":self.demo,"profiles":profiles,
             "agents":[agent("reviewer","v2"),agent("legacy","v1"),
                 agent("sleeper","stalled"),agent("crasher","broken")],
             "workspace":{"managed_root":managed}},
            {"id":"plain","name":"Plain","root":self.plain,"profiles":profiles,
             "agents":[agent("scribe","v2")],
             "workspace":{"default_mode":"managed","managed_root":self.base().join("managed-plain")}},
            {"id":"fixed","name":"Fixed","root":self.plain,"profiles":profiles,
             "agents":[agent("clerk","v2")]},
            {"id":"slow","name":"Slow","root":self.demo,"profiles":profiles,
             "agents":[agent("patient","v2")],
             "workspace":{"managed_root":self.base().join("managed-slow"),"retention_seconds":3600}},
            // This root contains the managed roots of the other projects.
            {"id":"wide","name":"Wide","root":self.base(),"profiles":profiles,
             "agents":[agent("surveyor","v2")]},
        ]))
        .unwrap()
    }
    /// Start a daemon on this host's data directory, as `agentmux daemon` does before it listens.
    async fn daemon(&self) -> TestApp {
        let data = self.base().join("data");
        let deadline = Instant::now() + Duration::from_secs(20);
        let store = loop {
            match Store::open(&data) {
                Ok(store) => break store,
                // The previous daemon may still be releasing its lock.
                Err(error) if Instant::now() > deadline => panic!("{error:#}"),
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        };
        store.configure(self.projects(&self.managed)).await.unwrap();
        let app = Application::new(
            Arc::new(store.clone()),
            Arc::new(AcpConnector),
            secret,
            None,
        );
        app.recover().await.unwrap();
        TestApp { app, store }
    }
    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    fn count(&self, method: &str) -> usize {
        self.calls()
            .iter()
            .filter(|c| c["method"] == method)
            .count()
    }
}
async fn run(app: &Application, action: Action) -> Result<Value> {
    app.access(Identity::owner()).execute(action).await
}
async fn eventually<T, F, Fut>(what: &str, mut probe: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = probe().await {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}
fn start(
    project: &str,
    agent: &str,
    key: &str,
    workspace: Option<(WorkspaceMode, Option<&Path>)>,
    text: Option<&str>,
) -> Action {
    Action::CreateWork(CreateWorkInput {
        project_id: project.into(),
        agent_id: Some(agent.into()),
        tree: None,
        request_key: key.into(),
        workspace: workspace.map(|(mode, path)| WorkspaceSelection {
            mode,
            path: path.map(|p| p.to_str().unwrap().to_owned()),
        }),
        content: text.map(|text| vec![json!({"type":"text","text":text})]),
    })
}
fn existing(path: &Path) -> Option<(WorkspaceMode, Option<&Path>)> {
    Some((WorkspaceMode::Existing, Some(path)))
}
const MANAGED: Option<(WorkspaceMode, Option<&Path>)> = Some((WorkspaceMode::Managed, None));
async fn show(app: &Application, work: &str) -> Value {
    run(
        app,
        Action::GetWork(WorkRef {
            work_id: work.into(),
        }),
    )
    .await
    .unwrap()
}
async fn close(app: &Application, work: &str) -> Value {
    run(
        app,
        Action::CloseWork(WorkRef {
            work_id: work.into(),
        }),
    )
    .await
    .unwrap()
}
fn id(work: &Value) -> String {
    work["workId"].as_str().unwrap().to_owned()
}
fn session(work: &Value) -> String {
    work["member"]["sessionId"].as_str().unwrap().to_owned()
}
fn path(work: &Value) -> PathBuf {
    work["workspace"]["path"].as_str().unwrap().into()
}
/// Wait until the member is active and its first input, if any, was accepted by the agent.
async fn settled(app: &Application, work: &str) -> Value {
    eventually("the member to accept its first input", || async {
        let work = show(app, work).await;
        let input = &work["initialInput"];
        (work["member"]["lifecycle"] == "active"
            && (input.is_null() || input["status"] == "accepted"))
            .then_some(work)
    })
    .await
}
/// Close the member session through the session API and wait for its process to be gone.
async fn end_session(app: &TestApp, session: &str) {
    let snapshot = run(
        app,
        Action::GetSession(SessionRef {
            session_id: session.into(),
        }),
    )
    .await
    .unwrap();
    run(
        app,
        Action::CloseSession(SessionControlInput {
            session_id: session.into(),
            connection_id: snapshot["connectionId"].as_str().unwrap().into(),
            control_rev: snapshot["controlRev"].as_i64().unwrap(),
        }),
    )
    .await
    .unwrap();
    eventually("the backend to exit", || async {
        app.store
            .session(session.into())
            .await
            .unwrap()
            .connection
            .is_none()
            .then_some(())
    })
    .await;
}
/// Repeat the explicit close until the cleanup leaves its waiting states.
async fn decided(app: &Application, work: &str) -> Value {
    eventually("a cleanup decision", || async {
        let work = close(app, work).await;
        (work["workspace"]["cleanup"]["state"] != "pending").then_some(work)
    })
    .await
}
fn kind(result: Result<Value>) -> ErrorKind {
    result.unwrap_err().kind
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_work_launches_the_agent_in_an_existing_checkout_once() {
    let world = World::new();
    let app = world.daemon().await;
    let checkout = world.demo.join("checkout");
    fs::create_dir(&checkout).unwrap();
    fs::write(checkout.join("notes.txt"), "uncommitted").unwrap();
    let request = start(
        "demo",
        "reviewer",
        "review-1",
        existing(&checkout),
        Some("Review my changes"),
    );
    // The creation answers from the durable record, before the agent has replied.
    let created = run(&app, request.clone()).await.unwrap();
    assert_eq!(created["state"], "active");
    assert_eq!(created["workspace"]["mode"], "existing");
    assert_eq!(created["workspace"]["state"], "ready");
    assert_eq!(path(&created), checkout);
    assert!(created["initialInput"]["submissionId"].is_string());
    let work = settled(&app, &id(&created)).await;
    assert_ne!(id(&work), session(&work));
    assert!(work["initialInput"]["messageId"].is_string());
    assert_eq!(work["member"]["open"]["status"], "accepted");

    // The process and the ACP session both use the caller's directory and receive the text once.
    let calls = world.calls();
    assert_eq!(
        calls.iter().map(|c| &c["method"]).collect::<Vec<_>>(),
        ["initialize", "session/new", "session/prompt"]
    );
    assert!(calls.iter().all(|c| c["cwd"] == json!(checkout)));
    assert_eq!(calls[1]["params"]["cwd"], json!(checkout));
    assert_eq!(
        calls[2]["params"]["prompt"],
        json!([{"type":"text","text":"Review my changes"}])
    );
    assert_eq!(calls[2]["params"]["idempotencyKey"], "review-1");
    let observed = eventually("the turn to finish", || async {
        let snapshot = app.store.snapshot(session(&work)).await.unwrap();
        (snapshot["foreground"]["state"] == "idle").then_some(snapshot)
    })
    .await;
    assert!(
        observed["entities"]
            .to_string()
            .contains("Review my changes")
    );
    // The submission is an ordinary one and can be looked up by its own identity.
    let submission = work["initialInput"]["submissionId"].as_str().unwrap();
    let receipt = run(
        &app,
        Action::GetSessionSubmission(SessionSubmissionRef {
            submission_id: submission.into(),
        }),
    )
    .await
    .unwrap();
    assert_eq!(receipt["sessionId"], json!(session(&work)));
    assert_eq!(receipt["status"], "accepted");

    // An identical retry observes the same Work and delivers nothing again.
    let retried = run(&app, request).await.unwrap();
    assert_eq!(retried, show(&app, &id(&work)).await);
    assert_eq!(
        kind(
            run(
                &app,
                start(
                    "demo",
                    "reviewer",
                    "review-1",
                    existing(&checkout),
                    Some("Something else")
                )
            )
            .await
        ),
        ErrorKind::Conflict
    );
    assert_eq!(
        kind(run(&app, start("demo", "reviewer", "review-1", None, None)).await),
        ErrorKind::Conflict
    );

    // A directory the project does not contain is refused before any agent starts.
    let outside = world.base().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, world.demo.join("escape")).unwrap();
    fs::write(world.demo.join("file.txt"), "not a directory").unwrap();
    for (attempt, (refused, expected)) in [
        (PathBuf::from("checkout"), ErrorKind::Invalid),
        (PathBuf::from("./checkout"), ErrorKind::Invalid),
        (world.demo.join("missing"), ErrorKind::Invalid),
        (world.demo.join("file.txt"), ErrorKind::Invalid),
        (outside.clone(), ErrorKind::Forbidden),
        (world.demo.join("escape"), ErrorKind::Forbidden),
        (
            world.demo.join("checkout/../../outside"),
            ErrorKind::Forbidden,
        ),
        (world.managed.clone(), ErrorKind::Forbidden),
    ]
    .into_iter()
    .enumerate()
    {
        let request = start(
            "demo",
            "reviewer",
            &format!("refused-{attempt}"),
            existing(&refused),
            Some("never delivered"),
        );
        assert_eq!(kind(run(&app, request).await), expected, "{refused:?}");
    }
    // An empty block list is not a prompt.
    let empty = Action::CreateWork(CreateWorkInput {
        project_id: "demo".into(),
        agent_id: Some("reviewer".into()),
        tree: None,
        request_key: "no-blocks".into(),
        workspace: None,
        content: Some(vec![]),
    });
    assert_eq!(kind(run(&app, empty).await), ErrorKind::Invalid);
    assert_eq!(
        kind(run(&app, start("demo", "nobody", "k", None, None)).await),
        ErrorKind::NotFound
    );
    assert_eq!(
        kind(run(&app, start("demo", "scribe", "k", None, None)).await),
        ErrorKind::NotFound
    );

    // A symlink into the project resolves to its real directory, which is what the Work records.
    symlink(&checkout, world.base().join("shortcut")).unwrap();
    let linked = run(
        &app,
        start(
            "demo",
            "reviewer",
            "linked",
            existing(&world.base().join("shortcut")),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(path(&linked), checkout);
    assert_eq!(linked["initialInput"], Value::Null);

    // Without a selection the Work uses the project root.
    let rooted = run(&app, start("demo", "reviewer", "rooted", None, None))
        .await
        .unwrap();
    assert_eq!(path(&rooted), world.demo);
    settled(&app, &id(&rooted)).await;
    settled(&app, &id(&linked)).await;
    // Three Works started three agents. Refused requests and retries started none.
    assert_eq!(world.count("session/prompt"), 1);
    assert_eq!(world.count("session/new"), 3);
    assert_eq!(world.count("initialize"), 3);

    // A v1 agent has no prompt idempotency, so the input joins its ordered queue exactly once.
    let legacy = run(
        &app,
        start(
            "demo",
            "legacy",
            "legacy-1",
            existing(&checkout),
            Some("hello v1"),
        ),
    )
    .await
    .unwrap();
    let legacy = eventually("the v1 turn to finish", || async {
        let work = show(&app, &id(&legacy)).await;
        (work["initialInput"]["execution"]["state"] == "finished").then_some(work)
    })
    .await;
    assert_eq!(legacy["initialInput"]["status"], "accepted");
    let prompts = world
        .calls()
        .into_iter()
        .filter(|c| c["method"] == "session/prompt" && c["version"] == 1)
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["params"]["prompt"][0]["text"], "hello v1");
    assert_eq!(prompts[0]["cwd"], json!(checkout));

    // Closing ends intake and leaves the user's directory and its uncommitted file alone.
    let closed = close(&app, &id(&work)).await;
    assert_eq!(closed["state"], "closed");
    assert_eq!(closed["workspace"]["cleanup"]["state"], "retained");
    assert_eq!(closed["workspace"]["cleanup"]["reason"], "user_owned");
    assert_eq!(closed["initialInput"]["status"], "accepted");
    assert_eq!(closed["member"]["lifecycle"], "active");
    assert_eq!(close(&app, &id(&work)).await, closed);
    app.sweep().await;
    assert_eq!(
        fs::read_to_string(checkout.join("notes.txt")).unwrap(),
        "uncommitted"
    );
    assert_eq!(
        kind(
            run(
                &app,
                Action::CloseWork(WorkRef {
                    work_id: "missing".into()
                })
            )
            .await
        ),
        ErrorKind::NotFound
    );
    app.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_works_get_independent_checkouts_and_careful_cleanup() {
    let world = World::new();
    let app = world.daemon().await;
    fs::write(world.demo.join(".gitignore"), "output.log\n").unwrap();
    git(&world.demo, &["add", ".gitignore"]);
    git(&world.demo, &["commit", "-q", "-m", "ignore agent output"]);
    let base = git(&world.demo, &["rev-parse", "HEAD"]);
    fs::write(world.demo.join("local.txt"), "uncommitted in the project").unwrap();

    let first = run(&app, start("demo", "reviewer", "m1", MANAGED, Some("go")))
        .await
        .unwrap();
    let second = run(&app, start("demo", "reviewer", "m2", MANAGED, Some("go")))
        .await
        .unwrap();
    for work in [&first, &second] {
        assert_eq!(work["workspace"]["mode"], "managed");
        assert_eq!(work["workspace"]["state"], "ready");
        assert_eq!(path(work), world.managed.join(id(work)));
        assert_eq!(work["workspace"]["managed"]["provider"], "git-worktree");
        assert_eq!(work["workspace"]["managed"]["baseCommit"], json!(base));
        assert_eq!(
            work["workspace"]["managed"]["branch"],
            json!(format!("agentmux/work-{}", id(work)))
        );
        // The checkout holds the committed tree, independent of the project's working files.
        assert_eq!(
            fs::read_to_string(path(work).join("README.md")).unwrap(),
            "demo\n"
        );
        assert!(!path(work).join("local.txt").exists());
    }
    assert_ne!(path(&first), path(&second));
    let (first, second) = (
        settled(&app, &id(&first)).await,
        settled(&app, &id(&second)).await,
    );
    assert_ne!(session(&first), session(&second));
    for work in [&first, &second] {
        let directory = json!(path(work));
        let calls = world
            .calls()
            .into_iter()
            .filter(|c| c["cwd"] == directory)
            .collect::<Vec<_>>();
        assert_eq!(
            calls.iter().map(|c| &c["method"]).collect::<Vec<_>>(),
            ["initialize", "session/new", "session/prompt"]
        );
        assert_eq!(calls[1]["params"]["cwd"], directory);
        let stored = app.store.session(session(work)).await.unwrap();
        assert_eq!(stored.launch.directory, path(work));
    }
    // A retry reuses the binding. No third directory or branch appears.
    let retried = run(&app, start("demo", "reviewer", "m1", MANAGED, Some("go")))
        .await
        .unwrap();
    assert_eq!(id(&retried), id(&first));
    assert_eq!(fs::read_dir(&world.managed).unwrap().count(), 2);

    // While the member's backend runs, the checkout is in use and stays.
    let closing = close(&app, &id(&first)).await;
    assert_eq!(closing["state"], "closed");
    assert_eq!(closing["workspace"]["cleanup"]["state"], "pending");
    assert_eq!(closing["workspace"]["cleanup"]["reason"], "active");
    assert_eq!(closing["member"]["lifecycle"], "active");
    app.sweep().await;
    assert!(path(&first).join("README.md").exists());
    // SessionEventOffset the backend exits, the clean checkout is removed through Git.
    end_session(&app, &session(&first)).await;
    let removed = decided(&app, &id(&first)).await;
    assert_eq!(removed["workspace"]["cleanup"]["state"], "removed");
    assert_eq!(removed["workspace"]["state"], "removed");
    assert_eq!(removed["workspace"]["path"], Value::Null);
    assert_eq!(
        removed["workspace"]["cleanup"]["evidence"]["branchDisposition"],
        "deleted"
    );
    assert!(!path(&first).exists());
    let listed = git(&world.demo, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains(path(&first).to_str().unwrap()));
    assert!(listed.contains(path(&second).to_str().unwrap()));
    assert!(!git(&world.demo, &["branch", "--list"]).contains(&id(&first)));
    assert_eq!(close(&app, &id(&first)).await, removed);
    // The other Work, the project and its uncommitted file are untouched.
    assert!(path(&second).join("README.md").exists());
    assert!(world.demo.join("local.txt").exists());
    assert_eq!(show(&app, &id(&second)).await["state"], "active");

    // An untracked file keeps the checkout. The periodic pass does not retry a kept one.
    fs::write(path(&second).join("scratch.txt"), "work in progress").unwrap();
    end_session(&app, &session(&second)).await;
    let kept = decided(&app, &id(&second)).await;
    assert_eq!(kept["workspace"]["cleanup"]["state"], "blocked");
    assert_eq!(kept["workspace"]["cleanup"]["reason"], "dirty");
    assert_eq!(
        kept["workspace"]["cleanup"]["evidence"]["changes"],
        json!(["?? scratch.txt"])
    );
    assert_eq!(kept["workspace"]["state"], "ready");
    app.sweep().await;
    assert_eq!(show(&app, &id(&second)).await, kept);
    assert_eq!(
        fs::read_to_string(path(&second).join("scratch.txt")).unwrap(),
        "work in progress"
    );
    // The same holds for a modified tracked file. Committing the work makes the checkout clean.
    fs::write(path(&second).join("README.md"), "changed\n").unwrap();
    let kept = close(&app, &id(&second)).await;
    assert_eq!(kept["workspace"]["cleanup"]["reason"], "dirty");
    git(&path(&second), &["add", "-A"]);
    git(&path(&second), &["commit", "-q", "-m", "agent work"]);
    let tip = git(&path(&second), &["rev-parse", "HEAD"]);
    let removed = close(&app, &id(&second)).await;
    assert_eq!(removed["workspace"]["cleanup"]["state"], "removed");
    assert!(!path(&second).exists());
    // The branch that carries the commit survives its checkout.
    assert_eq!(
        removed["workspace"]["cleanup"]["evidence"]["branchDisposition"],
        "kept"
    );
    let branch = format!("refs/heads/agentmux/work-{}", id(&second));
    assert_eq!(git(&world.demo, &["rev-parse", &branch]), tip);
    assert_eq!(fs::read_dir(&world.managed).unwrap().count(), 0);

    // A file that Git ignores exists in this checkout only. Git reports the tree as
    // clean and would delete the file with it, so the daemon counts it as work.
    let third = run(&app, start("demo", "reviewer", "m3", MANAGED, Some("go")))
        .await
        .unwrap();
    let third = settled(&app, &id(&third)).await;
    let artifact = path(&third).join("output.log");
    fs::write(&artifact, "the only copy of an agent artifact").unwrap();
    assert_eq!(git(&path(&third), &["status", "--porcelain"]), "");
    close(&app, &id(&third)).await;
    end_session(&app, &session(&third)).await;
    let kept = decided(&app, &id(&third)).await;
    assert_eq!(kept["workspace"]["cleanup"]["state"], "blocked");
    assert_eq!(kept["workspace"]["cleanup"]["reason"], "dirty");
    assert_eq!(
        kept["workspace"]["cleanup"]["evidence"]["changes"],
        json!(["!! output.log"])
    );
    assert_eq!(kept["workspace"]["path"], json!(path(&third)));
    app.sweep().await;
    assert_eq!(
        close(&app, &id(&third)).await["workspace"]["cleanup"]["reason"],
        "dirty"
    );
    assert_eq!(
        fs::read_to_string(&artifact).unwrap(),
        "the only copy of an agent artifact"
    );
    // Once the user has taken the artifact away, the clean checkout goes through Git, without force.
    fs::remove_file(&artifact).unwrap();
    let removed = close(&app, &id(&third)).await;
    assert_eq!(removed["workspace"]["cleanup"]["state"], "removed");
    assert_eq!(
        removed["workspace"]["cleanup"]["evidence"]["branchDisposition"],
        "deleted"
    );
    assert!(!path(&third).exists());
    assert_eq!(fs::read_dir(&world.managed).unwrap().count(), 0);
    app.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unverifiable_checkouts_are_kept_with_a_reason() {
    let world = World::new();
    let app = world.daemon().await;
    let mut works = Vec::new();
    for key in ["replaced", "foreign", "detached", "missing"] {
        let work = run(&app, start("demo", "reviewer", key, MANAGED, None))
            .await
            .unwrap();
        let work = settled(&app, &id(&work)).await;
        end_session(&app, &session(&work)).await;
        works.push(work);
    }
    let [replaced, foreign, detached, missing] = &works[..] else {
        unreachable!()
    };
    // This agent exits on its first prompt, which leaves a disconnected session
    // whose process the daemon saw exit.
    let waiting = run(
        &app,
        start("demo", "reviewer", "waiting", MANAGED, Some("lose-reply")),
    )
    .await
    .unwrap();
    let waiting = &eventually("the agent to exit", || async {
        let work = show(&app, &id(&waiting)).await;
        (work["member"]["lifecycle"] == "disconnected").then_some(work)
    })
    .await;
    assert_eq!(waiting["member"]["open"]["status"], "accepted");
    assert_eq!(waiting["initialInput"]["status"], "unknown");
    let cleanup = |work: &Value| work["workspace"]["cleanup"].clone();

    // Another directory at the recorded path is not the one this Work provisioned.
    let aside = world.base().join("aside");
    fs::rename(path(replaced), &aside).unwrap();
    fs::create_dir(path(replaced)).unwrap();
    fs::write(path(replaced).join("unrelated.txt"), "someone else's").unwrap();
    let kept = cleanup(&close(&app, &id(replaced)).await);
    assert_eq!(
        (&kept["state"], &kept["reason"]),
        (&json!("blocked"), &json!("replaced"))
    );
    assert!(path(replaced).join("unrelated.txt").exists());
    assert!(aside.join("README.md").exists());
    // A symlink at the recorded path is not followed either.
    fs::remove_file(path(replaced).join("unrelated.txt")).unwrap();
    fs::remove_dir(path(replaced)).unwrap();
    symlink(&aside, path(replaced)).unwrap();
    let kept = cleanup(&close(&app, &id(replaced)).await);
    assert_eq!(kept["reason"], "replaced");
    assert!(aside.join("README.md").exists());

    // A checkout whose commit is reachable from no branch would lose that commit.
    git(&path(detached), &["checkout", "-q", "--detach"]);
    fs::write(path(detached).join("idea.txt"), "unreferenced").unwrap();
    git(&path(detached), &["add", "idea.txt"]);
    git(&path(detached), &["commit", "-q", "-m", "detached work"]);
    let commit = git(&path(detached), &["rev-parse", "HEAD"]);
    let kept = cleanup(&close(&app, &id(detached)).await);
    assert_eq!(kept["reason"], "dirty");
    assert_eq!(kept["evidence"]["unreferencedCommit"], json!(commit));
    assert!(path(detached).join("idea.txt").exists());
    // Once a branch holds the commit, nothing is lost by removing the checkout.
    git(&path(detached), &["branch", "kept-idea"]);
    let removed = cleanup(&close(&app, &id(detached)).await);
    assert_eq!(removed["state"], "removed");
    assert_eq!(git(&world.demo, &["rev-parse", "kept-idea"]), commit);

    // A directory that someone else removed is reported, not recreated.
    fs::remove_dir_all(path(missing)).unwrap();
    let kept = cleanup(&close(&app, &id(missing)).await);
    assert_eq!(
        (&kept["state"], &kept["reason"]),
        (&json!("blocked"), &json!("missing"))
    );
    assert_eq!(
        show(&app, &id(missing)).await["workspace"]["state"],
        "ready"
    );

    // A project that no longer grants the managed root no longer owns what is inside it.
    let elsewhere = world.base().join("managed-elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    app.store
        .configure(world.projects(&elsewhere))
        .await
        .unwrap();
    let kept = cleanup(&close(&app, &id(foreign)).await);
    assert_eq!(
        (&kept["state"], &kept["reason"]),
        (&json!("blocked"), &json!("foreign"))
    );
    assert!(path(foreign).join("README.md").exists());
    // Its sessions cannot be resumed there either.
    let resume = || {
        run(
            &app,
            Action::ResumeSession(ResumeSessionInput {
                session_id: session(waiting),
                full_history: false,
            }),
        )
    };
    assert_eq!(kind(resume().await), ErrorKind::Forbidden);
    app.store
        .configure(world.projects(&world.managed))
        .await
        .unwrap();
    assert_eq!(
        cleanup(&close(&app, &id(foreign)).await)["state"],
        "removed"
    );
    assert!(!path(foreign).exists());

    // The background pass reclaims a closed Work by itself and ends its grant.
    app.store
        .close_work(id(waiting), Identity::owner())
        .await
        .unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    let (pass, token) = (app.clone(), stop.clone());
    let task = tokio::spawn(async move { pass.maintain(token).await });
    let removed = eventually("the background pass", || async {
        let work = show(&app, &id(waiting)).await;
        (work["workspace"]["cleanup"]["state"] == "removed").then_some(work)
    })
    .await;
    assert!(!path(waiting).exists());
    assert_eq!(removed["workspace"]["state"], "removed");
    stop.cancel();
    task.await.unwrap();
    // A reclaimed workspace no longer authorizes its session.
    let refused = resume().await.unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict);
    assert_eq!(refused.message, "managed workspace was reclaimed");
    app.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_selection_follows_project_policy_and_reports_failures() {
    let world = World::new();
    let app = world.daemon().await;
    // A project without a managed root offers no managed workspace.
    assert_eq!(
        kind(run(&app, start("fixed", "clerk", "k1", MANAGED, None)).await),
        ErrorKind::Forbidden
    );
    // The daemon places a managed checkout. The caller cannot name its path.
    let named = Some((WorkspaceMode::Managed, Some(world.managed.as_path())));
    assert_eq!(
        kind(run(&app, start("demo", "reviewer", "k2", named, None)).await),
        ErrorKind::Invalid
    );
    // The project default is managed, but its root is no Git repository: nothing
    // is recorded and no agent runs in a fallback directory.
    assert_eq!(
        kind(run(&app, start("plain", "scribe", "k3", None, Some("go"))).await),
        ErrorKind::Unavailable
    );
    assert_eq!(
        app.store.sessions(None).await.unwrap()["sessions"],
        json!([])
    );
    assert_eq!(world.calls().len(), 0);
    // An explicit selection takes precedence over the project default.
    let chosen = run(
        &app,
        start("plain", "scribe", "k3", existing(&world.plain), Some("go")),
    )
    .await
    .unwrap();
    assert_eq!(chosen["workspace"]["mode"], "existing");
    assert_eq!(path(&settled(&app, &id(&chosen)).await), world.plain);

    // Retention keeps a released, clean checkout until it has elapsed.
    let slow = run(&app, start("slow", "patient", "k4", MANAGED, None))
        .await
        .unwrap();
    let slow = settled(&app, &id(&slow)).await;
    assert_eq!(slow["workspace"]["retentionSeconds"], 3600);
    // A managed checkout is never bound as an existing directory, not even
    // through another project whose root contains it.
    let before = world.calls().len();
    let nested = path(&slow).join("nested");
    fs::create_dir(&nested).unwrap();
    for inside in [path(&slow), nested.clone(), world.managed.clone()] {
        let borrowed = run(
            &app,
            start("wide", "surveyor", "k4-borrowed", existing(&inside), None),
        )
        .await
        .unwrap_err();
        assert_eq!(borrowed.kind, ErrorKind::Forbidden, "{inside:?}");
        assert_eq!(
            borrowed.message,
            "workspace path belongs to a managed workspace root"
        );
    }
    assert_eq!(world.calls().len(), before);
    fs::remove_dir(&nested).unwrap();
    end_session(&app, &session(&slow)).await;
    let waiting = close(&app, &id(&slow)).await;
    assert_eq!(waiting["workspace"]["cleanup"]["state"], "pending");
    assert_eq!(waiting["workspace"]["cleanup"]["reason"], "retention");
    assert_eq!(
        waiting["workspace"]["cleanup"]["evidence"]["dueAt"],
        json!(waiting["closedAt"].as_i64().unwrap() + 3_600_000)
    );
    app.sweep().await;
    assert!(path(&slow).join("README.md").exists());

    // A provider failure after the reservation is recorded on the Work and never retried blindly.
    let locked = fs::Permissions::from_mode(0o555);
    fs::set_permissions(&world.managed, locked).unwrap();
    let before = world.calls().len();
    let failed = run(&app, start("demo", "reviewer", "k5", MANAGED, Some("go")))
        .await
        .unwrap();
    fs::set_permissions(&world.managed, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(failed["state"], "active");
    assert_eq!(failed["workspace"]["state"], "failed");
    assert_eq!(failed["workspace"]["path"], Value::Null);
    assert_eq!(
        failed["workspace"]["reservedPath"],
        json!(world.managed.join(id(&failed)))
    );
    assert!(
        failed["workspace"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("git worktree add failed")
    );
    assert_eq!(failed["member"]["sessionId"], Value::Null);
    assert_eq!(failed["initialInput"]["status"], "cancelled_before_send");
    let retried = run(&app, start("demo", "reviewer", "k5", MANAGED, Some("go")))
        .await
        .unwrap();
    assert_eq!(retried, failed);
    assert_eq!(world.calls().len(), before);
    assert_eq!(fs::read_dir(&world.managed).unwrap().count(), 0);
    let closed = close(&app, &id(&failed)).await;
    assert_eq!(closed["workspace"]["cleanup"]["state"], "retained");
    assert_eq!(closed["workspace"]["cleanup"]["reason"], "not_provisioned");
    app.shutdown().await;
}

/// The first input is recorded before the agent is known. Once the member
/// connects, input that its backend cannot take is rejected instead of delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_input_is_checked_against_the_connected_backend() {
    let world = World::new();
    let app = world.daemon().await;
    // The fixture agents advertise no image support in either protocol version.
    let image = vec![json!({"type":"image","data":"aGVsbG8=","mimeType":"image/png"})];
    for (agent, key) in [("reviewer", "image-v2"), ("legacy", "image-v1")] {
        let request = Action::CreateWork(CreateWorkInput {
            project_id: "demo".into(),
            agent_id: Some(agent.into()),
            tree: None,
            request_key: key.into(),
            workspace: None,
            content: Some(image.clone()),
        });
        // The record is accepted, because some agent could take this input.
        let created = run(&app, request).await.unwrap();
        assert_eq!(created["initialInput"]["status"], "registered");
        let work = eventually("the member to connect", || async {
            let work = show(&app, &id(&created)).await;
            (work["member"]["lifecycle"] == "active").then_some(work)
        })
        .await;
        assert_eq!(work["member"]["open"]["status"], "accepted");
        assert_eq!(work["initialInput"]["status"], "rejected", "{agent}");
        assert_eq!(
            work["initialInput"]["reason"],
            "agent does not support image inputs"
        );
        assert_eq!(work["initialInput"]["messageId"], Value::Null);
        // The member is still an ordinary session that takes input it supports.
        let sent = run(
            &app,
            Action::CreateSessionSubmission(CreateSessionSubmissionInput {
                session_id: session(&work),
                request_key: "follow-up".into(),
                content: vec![json!({"type":"text","text":format!("text for {agent}")})],
            }),
        )
        .await
        .unwrap();
        assert_eq!(sent["sessionId"], json!(session(&work)));
    }
    let prompts = eventually("both follow-ups", || async {
        let prompts = world
            .calls()
            .into_iter()
            .filter(|c| c["method"] == "session/prompt")
            .collect::<Vec<_>>();
        (prompts.len() == 2).then_some(prompts)
    })
    .await;
    // No agent ever received the image.
    assert!(
        prompts
            .iter()
            .all(|c| c["params"]["prompt"][0]["type"] == "text")
    );
    assert_eq!(world.count("session/new"), 2);
    app.shutdown().await;
}

/// Managed workspaces exist only where `daemon.toml` grants a root for them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_configuration_grants_managed_workspaces_explicitly() {
    let scratch = Scratch::new();
    let base = scratch.0.clone();
    for directory in ["demo", "nested/inner", "managed"] {
        fs::create_dir_all(base.join(directory)).unwrap();
    }
    let paths = Paths {
        directory: base.join("data"),
    };
    let file = base.join("daemon.toml");
    let read = |text: &str| {
        fs::write(&file, text).unwrap();
        DaemonConfig::read(&paths, Some(&file), vec![])
    };
    let project = |id: &str, root: &str, workspace: &str| {
        format!("[[projects]]\nid = \"{id}\"\nname = \"{id}\"\nroot = \"{root}\"\n{workspace}\n")
    };
    // Paths are resolved from the configuration file and kept in canonical form.
    let granted = project(
        "demo",
        "demo",
        "[projects.workspace]\nmanaged_root = \"managed\"\ndefault_mode = \"managed\"\nretention_seconds = 90",
    ) + &project("plain", "nested", "");
    let granted = read(&granted).unwrap();
    let policy = &granted.projects[0].workspace;
    assert_eq!(policy.managed_root, Some(base.join("managed")));
    assert_eq!(policy.default_mode, Some(WorkspaceMode::Managed));
    assert_eq!(policy.retention_seconds, 90);
    // A project that says nothing offers existing directories only.
    assert_eq!(granted.projects[1].workspace, WorkspacePolicy::default());
    let store = Store::open(&base.join("data")).unwrap();
    store.configure(granted.projects).await.unwrap();
    let projects = store.list_projects(None).await.unwrap();
    assert_eq!(
        projects["projects"][0]["workspace"],
        json!({"defaultMode":"managed","modes":["existing","managed"]})
    );
    assert_eq!(
        projects["projects"][1]["workspace"],
        json!({"defaultMode":"existing","modes":["existing"]})
    );
    assert_eq!(store.managed_roots().await.unwrap(), [base.join("managed")]);

    for (workspace, problem) in [
        (
            "default_mode = \"managed\"",
            "requires workspace.managed_root",
        ),
        ("managed_root = \"missing\"", "managed workspace root"),
        ("managed_root = \"daemon.toml\"", "must be a directory"),
        ("managed_root = \".\"", "cannot contain a project root"),
        ("managed_root = \"demo\"", "cannot contain a project root"),
        (
            "managed_root = \"managed\"\nretention_seconds = 999999999999",
            "ten years",
        ),
        (
            "managed_root = \"managed\"\ndefault_mode = \"shared\"",
            "invalid configuration",
        ),
        (
            "managed_root = \"managed\"\nshared = true",
            "invalid configuration",
        ),
    ] {
        let text = project(
            "demo",
            "demo",
            &format!("[projects.workspace]\n{workspace}"),
        );
        let error = format!("{:#}", read(&text).err().unwrap());
        assert!(error.contains(problem), "{workspace}: {error}");
    }
    // The managed root of one project cannot hold the root of another either.
    let nested = project(
        "demo",
        "demo",
        "[projects.workspace]\nmanaged_root = \"nested\"",
    ) + &project("inner", "nested/inner", "");
    let error = format!("{:#}", read(&nested).err().unwrap());
    assert!(error.contains("cannot contain a project root"), "{error}");
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}
/// Each runtime is one daemon lifetime on the same data directory.
#[test]
fn works_keep_their_binding_and_release_evidence_across_restarts() {
    let world = World::new();
    let checkout = world.demo.join("checkout");
    fs::create_dir(&checkout).unwrap();
    fs::write(checkout.join("notes.txt"), "uncommitted").unwrap();

    let daemon = runtime();
    let (kept, owned) = daemon.block_on(async {
        let app = world.daemon().await;
        let kept = run(
            &app,
            start("demo", "reviewer", "kept", existing(&checkout), Some("one")),
        )
        .await
        .unwrap();
        let owned = run(
            &app,
            start("demo", "reviewer", "owned", MANAGED, Some("two")),
        )
        .await
        .unwrap();
        let works = (
            settled(&app, &id(&kept)).await,
            settled(&app, &id(&owned)).await,
        );
        // A graceful stop waits for every agent process.
        app.shutdown().await;
        works
    });
    drop(daemon);

    let daemon = runtime();
    daemon.block_on(async {
        let app = world.daemon().await;
        for before in [&kept, &owned] {
            let after = show(&app, &id(before)).await;
            assert_eq!(after["workspace"], before["workspace"]);
            assert_eq!(after["initialInput"], before["initialInput"]);
            assert_eq!(session(&after), session(before));
            assert_eq!(after["member"]["lifecycle"], "disconnected");
        }
        // The retry after a restart still finds the Work and resubmits nothing.
        let retried = run(
            &app,
            start("demo", "reviewer", "kept", existing(&checkout), Some("one")),
        )
        .await
        .unwrap();
        assert_eq!(id(&retried), id(&kept));
        assert_eq!(world.count("session/prompt"), 2);
        // Resuming a member uses the stored binding again.
        for work in [&kept, &owned] {
            let resumed = run(
                &app,
                Action::ResumeSession(ResumeSessionInput {
                    session_id: session(work),
                    full_history: false,
                }),
            )
            .await
            .unwrap();
            assert_eq!(resumed["lifecycle"], "active");
            let directory = json!(path(work));
            let resumes = world
                .calls()
                .into_iter()
                .filter(|c| c["method"] == "session/resume" && c["cwd"] == directory)
                .collect::<Vec<_>>();
            assert_eq!(resumes.len(), 1);
            assert_eq!(resumes[0]["params"]["cwd"], directory);
        }
        assert_eq!(world.count("session/prompt"), 2);
    });
    // This daemon is lost without recording that its agents exited.
    daemon.shutdown_background();

    let daemon = runtime();
    daemon.block_on(async {
        let app = world.daemon().await;
        let closed = close(&app, &id(&kept)).await;
        assert_eq!(closed["workspace"]["cleanup"]["state"], "retained");
        assert!(checkout.join("notes.txt").exists());
        // No exit was observed for the managed member, so its checkout is not touched.
        let unverified = close(&app, &id(&owned)).await;
        assert_eq!(unverified["workspace"]["cleanup"]["state"], "blocked");
        assert_eq!(unverified["workspace"]["cleanup"]["reason"], "unverified");
        app.sweep().await;
        assert!(path(&owned).join("README.md").exists());
        // The member can still be resumed there. Seeing that new process exit proves
        // nothing about the one the lost daemon left behind, so the checkout stays.
        run(
            &app,
            Action::ResumeSession(ResumeSessionInput {
                session_id: session(&owned),
                full_history: false,
            }),
        )
        .await
        .unwrap();
        let active = close(&app, &id(&owned)).await;
        assert_eq!(active["workspace"]["cleanup"]["reason"], "active");
        end_session(&app, &session(&owned)).await;
        let held = decided(&app, &id(&owned)).await;
        assert_eq!(held["workspace"]["cleanup"]["state"], "blocked");
        assert_eq!(held["workspace"]["cleanup"]["reason"], "unverified");
        app.sweep().await;
        assert!(path(&owned).join("README.md").exists());
        app.shutdown().await;
    });
    // A graceful stop and another restart do not change that either.
    let daemon = runtime();
    daemon.block_on(async {
        let app = world.daemon().await;
        app.sweep().await;
        let held = close(&app, &id(&owned)).await;
        assert_eq!(held["workspace"]["cleanup"]["state"], "blocked");
        assert_eq!(held["workspace"]["cleanup"]["reason"], "unverified");
        assert_eq!(held["workspace"]["path"], json!(path(&owned)));
        assert!(path(&owned).join("README.md").exists());
        app.shutdown().await;
    });
}

/// A backend process exists before it answers `initialize`. The daemon records
/// the launch first, so a daemon that dies in between still knows the checkout was used.
#[test]
fn a_launch_is_on_record_before_its_process_starts() {
    let world = World::new();
    let daemon = runtime();
    let (stalled, process) = daemon.block_on(async {
        let app = world.daemon().await;
        // A launch that fails in view of the daemon leaves nothing behind. Its
        // process was seen to exit, so the clean checkout is reclaimed.
        let failed = run(&app, start("demo", "crasher", "failed", MANAGED, None))
            .await
            .unwrap();
        let failed = eventually("the failed launch", || async {
            let work = show(&app, &id(&failed)).await;
            (work["member"]["open"]["status"] != "registered").then_some(work)
        })
        .await;
        assert_ne!(failed["member"]["lifecycle"], "active");
        let removed = decided(&app, &id(&failed)).await;
        assert_eq!(removed["workspace"]["cleanup"]["state"], "removed");
        assert!(!world.managed.join(id(&failed)).exists());

        let stalled = run(&app, start("demo", "sleeper", "stalled", MANAGED, None))
            .await
            .unwrap();
        let (process, directory) = eventually("the stalled agent to start", || async {
            let marker = fs::read_to_string(world.stalled()).ok()?;
            serde_json::from_str::<(u32, PathBuf)>(&marker).ok()
        })
        .await;
        assert_eq!(directory, path(&stalled));
        // The process runs in the checkout and no ACP connection exists yet.
        let opening = show(&app, &id(&stalled)).await;
        assert_eq!(opening["member"]["lifecycle"], "opening");
        let closing = close(&app, &id(&stalled)).await;
        assert_eq!(closing["workspace"]["cleanup"]["state"], "pending");
        assert_eq!(closing["workspace"]["cleanup"]["reason"], "active");
        (stalled, process)
    });
    // This daemon is lost while the agent is still starting.
    daemon.shutdown_background();

    let daemon = runtime();
    daemon.block_on(async {
        let app = world.daemon().await;
        app.sweep().await;
        let held = show(&app, &id(&stalled)).await;
        assert_eq!(held["workspace"]["cleanup"]["state"], "blocked");
        assert_eq!(held["workspace"]["cleanup"]["reason"], "unverified");
        assert_eq!(
            held["workspace"]["cleanup"]["evidence"]["detail"],
            "a backend process was started in this directory and the daemon did not observe it exit"
        );
        assert_eq!(held["workspace"]["path"], json!(path(&stalled)));
        // Neither the periodic pass nor an explicit close removes it.
        app.sweep().await;
        let again = close(&app, &id(&stalled)).await;
        assert_eq!(again["workspace"]["cleanup"]["state"], "blocked");
        assert_eq!(again["workspace"]["cleanup"]["reason"], "unverified");
        assert!(path(&stalled).join("README.md").exists());
        app.shutdown().await;
    });
    // The test host reaps the agent that the lost daemon could not.
    let _ = Command::new("kill")
        .args(["-9", &process.to_string()])
        .status();
}

/// A Work is durable once it is recorded. A daemon that stops before it reached
/// the agent leaves the launch and the first input to its successor.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recorded_works_are_launched_and_delivered_after_a_crash() {
    let world = World::new();
    let checkout = world.demo.join("checkout");
    fs::create_dir(&checkout).unwrap();
    // Record two Works the way `start_work` does, without dispatching anything.
    let store = Store::open(&world.base().join("data")).unwrap();
    store
        .configure(world.projects(&world.managed))
        .await
        .unwrap();
    let mut recorded = Vec::new();
    for (key, words) in [
        ("unopened", "after the crash"),
        ("undelivered", "after the resume"),
    ] {
        let work = agentmux_core::id();
        let mut launch = store
            .launch("demo".into(), "reviewer".into())
            .await
            .unwrap();
        launch.directory = checkout.clone();
        launch.workspace = Some(WorkspaceGrant {
            work_id: work.clone(),
            mode: WorkspaceMode::Existing,
        });
        let content = vec![json!({"type":"text","text":words})];
        let registration = store
            .register_work(NewWork {
                id: work.clone(),
                launch,
                key: key.into(),
                params: json!({"projectId":"demo","agentId":"reviewer",
                    "workspace":{"mode":"existing","path":checkout},"content":content}),
                content: Some(content),
                retention_ms: 0,
                actor: Identity::owner(),
            })
            .await
            .unwrap();
        assert!(registration.fresh);
        recorded.push((work, registration.member.unwrap()));
    }
    // The second member became active, and the daemon stopped before sending its input.
    let (member, open) = recorded[1].1.clone();
    let lost = "lost-connection".to_owned();
    store
        .attach(member.clone(), lost.clone(), 2, json!({}))
        .await
        .unwrap();
    let attempt = store
        .claim(
            Some(open.clone()),
            member.clone(),
            lost.clone(),
            "session/new".into(),
            Some(("number".into(), "1".into())),
        )
        .await
        .unwrap();
    store
        .activate(member, lost, "native-lost".into(), 2, Some((open, attempt)))
        .await
        .unwrap();
    drop(store);
    let (unopened, undelivered) = (recorded[0].0.clone(), recorded[1].0.clone());

    // The next daemon launches the recorded member and delivers its input once.
    let app = world.daemon().await;
    let work = settled(&app, &unopened).await;
    assert_eq!(work["member"]["open"]["status"], "accepted");
    let calls = world.calls();
    assert_eq!(
        calls.iter().map(|c| &c["method"]).collect::<Vec<_>>(),
        ["initialize", "session/new", "session/prompt"]
    );
    assert!(calls.iter().all(|c| c["cwd"] == json!(checkout)));
    assert_eq!(calls[2]["params"]["prompt"][0]["text"], "after the crash");
    assert_eq!(calls[2]["params"]["idempotencyKey"], "unopened");
    // A retry of the original request observes that Work and adds nothing.
    let retried = run(
        &app,
        start(
            "demo",
            "reviewer",
            "unopened",
            existing(&checkout),
            Some("after the crash"),
        ),
    )
    .await
    .unwrap();
    assert_eq!(retried, work);
    assert_eq!(world.calls().len(), 3);

    // The other member had been active, so its input waits for an explicit resume.
    let waiting = show(&app, &undelivered).await;
    assert_eq!(waiting["member"]["lifecycle"], "disconnected");
    assert_eq!(waiting["initialInput"]["status"], "registered");
    run(
        &app,
        Action::ResumeSession(ResumeSessionInput {
            session_id: session(&waiting),
            full_history: false,
        }),
    )
    .await
    .unwrap();
    let delivered = settled(&app, &undelivered).await;
    assert!(delivered["initialInput"]["messageId"].is_string());
    let prompts = world
        .calls()
        .into_iter()
        .filter(|c| c["method"] == "session/prompt")
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 2);
    assert_eq!(
        prompts[1]["params"]["prompt"][0]["text"],
        "after the resume"
    );
    assert_eq!(prompts[1]["params"]["idempotencyKey"], "undelivered");
    assert_eq!(prompts[1]["params"]["sessionId"], "native-lost");
    assert_eq!(prompts[1]["cwd"], json!(checkout));
    app.shutdown().await;
}

/// Connections for an in-process listener. Each request brings its own stream.
struct Pipe(mpsc::Receiver<DuplexStream>);
impl axum::serve::Listener for Pipe {
    type Io = DuplexStream;
    type Addr = ();
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.0.recv().await {
            Some(stream) => (stream, ()),
            None => std::future::pending().await,
        }
    }
    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(())
    }
}
struct Rest(mpsc::Sender<DuplexStream>);
impl Rest {
    fn serve(app: &Application, local: bool) -> Self {
        let (connect, accept) = mpsc::channel(8);
        let router = http::management(app.clone(), local);
        tokio::spawn(async move { axum::serve(Pipe(accept), router).await });
        Self(connect)
    }
    /// One HTTP/1.1 exchange: the status, the server version header and the JSON body.
    async fn call(
        &self,
        method: &str,
        route: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (u16, Option<String>, Value) {
        let (mut client, server) = tokio::io::duplex(1 << 20);
        self.0.send(server).await.unwrap();
        let body = body.map(|body| body.to_string()).unwrap_or_default();
        let mut request = format!(
            "{method} {route} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\
             content-type: application/json\r\ncontent-length: {}\r\n",
            body.len()
        );
        for (name, value) in headers {
            request += &format!("{name}: {value}\r\n");
        }
        request += "\r\n";
        request += &body;
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).await.unwrap();
        let response = String::from_utf8(response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let version = head.lines().find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            name.eq_ignore_ascii_case(SERVER_VERSION)
                .then(|| value.to_owned())
        });
        (
            status,
            version,
            serde_json::from_str(body).unwrap_or(Value::Null),
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_serves_works_under_api_with_the_shared_checks() {
    let world = World::new();
    let app = world.daemon().await;
    let checkout = world.demo.join("checkout");
    fs::create_dir(&checkout).unwrap();
    let local = Rest::serve(&app, true);
    let expected = [(EXPECTED_VERSION, RELEASE)];

    let (status, version, info) = local.call("GET", "/api/v1/server-info", &[], None).await;
    assert_eq!((status, version.as_deref()), (200, Some(RELEASE)));
    for tool in [
        "agentmux_create_work",
        "agentmux_get_work",
        "agentmux_close_work",
        "agentmux_create_session",
    ] {
        assert!(info["tools"].as_array().unwrap().contains(&json!(tool)));
    }
    let request = json!({
        "projectId":"demo","agentId":"reviewer","requestKey":"rest-1",
        "workspace":{"mode":"existing","path":checkout},
        "content":[{"type":"text","text":"Review my changes"}],
    });
    // A write needs the version the client negotiated, as every management write does.
    let (status, version, _) = local
        .call("POST", "/api/works", &[], Some(request.clone()))
        .await;
    assert_eq!((status, version.as_deref()), (428, Some(RELEASE)));
    let stale = [(EXPECTED_VERSION, "0.0.0-other")];
    let (status, ..) = local
        .call("POST", "/api/works", &stale, Some(request.clone()))
        .await;
    assert_eq!(status, 412);
    assert_eq!(world.calls().len(), 0);
    let (status, _, created) = local
        .call("POST", "/api/works", &expected, Some(request.clone()))
        .await;
    assert_eq!(status, 200);
    assert_eq!(created["workspace"]["path"], json!(checkout));
    let work = id(&created);
    let ready = settled(&app, &work).await;
    let (status, _, read) = local
        .call("GET", &format!("/api/works/{work}"), &[], None)
        .await;
    assert_eq!((status, &read), (200, &ready));
    // A retry over REST returns the same Work. Other arguments conflict.
    let (status, _, retried) = local
        .call("POST", "/api/works", &expected, Some(request.clone()))
        .await;
    assert_eq!((status, &retried), (200, &ready));
    let mut changed = request.clone();
    changed["content"][0]["text"] = json!("Something else");
    let (status, _, fault) = local
        .call("POST", "/api/works", &expected, Some(changed))
        .await;
    assert_eq!((status, &fault["kind"]), (409, &json!("conflict")));
    assert_eq!(world.count("session/prompt"), 1);

    // Remote callers name daemon paths. Relative and escaping ones are refused.
    for (path, status) in [
        (json!("checkout"), 400),
        (json!("."), 400),
        (json!(world.base().join("outside")), 400),
        (json!(world.base()), 403),
    ] {
        let mut refused = request.clone();
        refused["requestKey"] = json!(format!("refused-{path}"));
        refused["workspace"]["path"] = path.clone();
        let (found, ..) = local
            .call("POST", "/api/works", &expected, Some(refused))
            .await;
        assert_eq!(found, status, "{path}");
    }
    let mut unknown = request.clone();
    unknown["workspace"]["mode"] = json!("shared");
    let (status, ..) = local
        .call("POST", "/api/works", &expected, Some(unknown))
        .await;
    assert_eq!(status, 400);
    let (status, _, fault) = local.call("GET", "/api/works/missing", &[], None).await;
    assert_eq!((status, &fault["kind"]), (404, &json!("not_found")));
    // The identifier belongs to the path only.
    let (status, ..) = local
        .call(
            "POST",
            &format!("/api/works/{work}/close"),
            &expected,
            Some(json!({"workId":work})),
        )
        .await;
    assert_eq!(status, 400);

    // Work routes exist under `/api` only, and session routes stay where they were.
    let (status, ..) = local
        .call("GET", &format!("/api/v1/works/{work}"), &[], None)
        .await;
    assert_eq!(status, 404);
    let (status, version, _) = local.call("GET", "/api/elsewhere", &[], None).await;
    assert_eq!((status, version.as_deref()), (404, Some(RELEASE)));
    let (status, _, sessions) = local.call("GET", "/api/v1/sessions", &[], None).await;
    assert_eq!(status, 200);
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
    let (status, _, opened) = local
        .call(
            "POST",
            "/api/v1/sessions",
            &expected,
            Some(json!({"projectId":"demo","agentId":"reviewer","requestKey":"direct"})),
        )
        .await;
    assert_eq!((status, &opened["kind"]), (200, &json!("open")));
    eventually("the direct session", || async {
        let state = app
            .store
            .snapshot(opened["sessionId"].as_str().unwrap().into())
            .await
            .unwrap();
        (state["lifecycle"] == "active").then_some(())
    })
    .await;
    // A session opened directly still starts in the project root.
    let direct = world.calls();
    let direct = direct
        .iter()
        .rfind(|c| c["method"] == "session/new")
        .unwrap();
    assert_eq!(direct["cwd"], json!(world.demo));
    assert_eq!(direct["params"]["cwd"], json!(world.demo));

    // A network listener authenticates every Work route with the paired device token.
    let network = Rest::serve(&app, false);
    app.store
        .issue("laptop".into(), "device-token")
        .await
        .unwrap();
    let route = format!("/api/works/{work}");
    let (status, version, _) = network.call("GET", &route, &[], None).await;
    assert_eq!((status, version.as_deref()), (401, Some(RELEASE)));
    let wrong = [("authorization", "Bearer something-else")];
    assert_eq!(network.call("GET", &route, &wrong, None).await.0, 401);
    let bearer = ("authorization", "Bearer device-token");
    let (status, _, read) = network.call("GET", &route, &[bearer], None).await;
    assert_eq!((status, &read), (200, &ready));
    let close = format!("/api/works/{work}/close");
    assert_eq!(network.call("POST", &close, &[], None).await.0, 401);
    assert_eq!(network.call("POST", &close, &[bearer], None).await.0, 428);
    let (status, _, closed) = network
        .call("POST", &close, &[bearer, expected[0]], None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(closed["state"], "closed");
    assert_eq!(closed["workspace"]["cleanup"]["state"], "retained");
    // The closing device is recorded with the closure.
    assert_eq!(closed["closedBy"]["actor"], "device");
    assert!(closed["closedBy"]["credentialId"].is_string());
    let (_, _, again) = local.call("POST", &close, &expected, None).await;
    assert_eq!(again["closedAt"], closed["closedAt"]);
    assert_eq!(again["closedBy"], closed["closedBy"]);
    assert!(checkout.exists());
    app.shutdown().await;
}

/// A line-delimited MCP client on the other end of an in-process stream.
struct Host {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<DuplexStream>>>,
    write: tokio::io::WriteHalf<DuplexStream>,
    next: i64,
}
impl Host {
    async fn connect(app: &Application) -> Self {
        let endpoint = app.access(Identity {
            actor: "mcp_owner".into(),
            credential_id: None,
        });
        let server = McpServer::new(endpoint).await.unwrap();
        let (near, far) = tokio::io::duplex(1 << 20);
        tokio::spawn(async move {
            let running = server.serve(tokio::io::split(far)).await.unwrap();
            let _ = running.waiting().await;
        });
        let (read, write) = tokio::io::split(near);
        let mut host = Self {
            lines: BufReader::new(read).lines(),
            write,
            next: 0,
        };
        host.request(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
                "clientInfo":{"name":"work-tests","version":"1"}}),
        )
        .await;
        host.send(json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}))
            .await;
        host
    }
    async fn send(&mut self, frame: Value) {
        self.write
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        loop {
            let line = self.lines.next_line().await.unwrap().unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply["id"] == json!(id) {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply["result"].clone();
            }
        }
    }
    async fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
            .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_tools_share_the_work_operations() {
    let world = World::new();
    let app = world.daemon().await;
    let mut host = Host::connect(&app).await;
    let listed = host.request("tools/list", json!({})).await;
    let tools = listed["tools"].as_array().unwrap();
    assert_eq!(tools.len(), Operation::ALL.len() - 1);
    assert!(
        tools
            .iter()
            .all(|tool| tool["name"] != "agentmux_get_work_member_context")
    );
    let tool = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
    let schema = &tool("agentmux_create_work")["inputSchema"];
    assert_eq!(schema["required"], json!(["projectId", "requestKey"]));
    assert!(schema["properties"]["workspace"].is_object());
    assert_eq!(
        tool("agentmux_get_work")["annotations"]["readOnlyHint"],
        true
    );
    assert_eq!(
        tool("agentmux_close_work")["annotations"]["readOnlyHint"],
        false
    );
    assert_eq!(
        tool("agentmux_close_work")["inputSchema"]["required"],
        json!(["workId"])
    );

    let arguments = json!({
        "projectId":"demo","agentId":"reviewer","requestKey":"mcp-1",
        "workspace":{"mode":"managed"},
        "content":[{"type":"text","text":"Review my changes"}],
    });
    let started = host.tool("agentmux_create_work", arguments.clone()).await;
    assert_ne!(started["isError"], true, "{started}");
    let created = &started["structuredContent"];
    let work = id(created);
    assert_eq!(created["workspace"]["mode"], "managed");
    assert_eq!(path(created), world.managed.join(&work));
    let ready = settled(&app, &work).await;
    // The same operation answers the CLI, REST and MCP.
    let read = host.tool("agentmux_get_work", json!({"workId":work})).await;
    assert_eq!(read["structuredContent"], ready);
    let retried = host.tool("agentmux_create_work", arguments).await;
    assert_eq!(retried["structuredContent"], ready);
    assert_eq!(world.count("session/prompt"), 1);
    let prompt = world
        .calls()
        .into_iter()
        .find(|c| c["method"] == "session/prompt")
        .unwrap();
    assert_eq!(prompt["cwd"], json!(path(&ready)));

    // MCP callers name daemon paths, so a relative one is refused like over REST.
    let refused = host
        .tool(
            "agentmux_create_work",
            json!({"projectId":"demo","agentId":"reviewer","requestKey":"mcp-2",
                "workspace":{"mode":"existing","path":"."}}),
        )
        .await;
    assert_eq!(refused["isError"], true);
    assert_eq!(refused["structuredContent"]["kind"], "invalid");
    let missing = host
        .tool("agentmux_get_work", json!({"workId":"missing"}))
        .await;
    assert_eq!(missing["structuredContent"]["kind"], "not_found");

    end_session(&app, &session(&ready)).await;
    // Each call is an explicit close, which retries the cleanup.
    let deadline = Instant::now() + Duration::from_secs(30);
    let closed = loop {
        let reply = host
            .tool("agentmux_close_work", json!({"workId":work}))
            .await;
        let closed = reply["structuredContent"].clone();
        if closed["workspace"]["cleanup"]["state"] == "removed" {
            break closed;
        }
        assert!(Instant::now() < deadline, "{closed}");
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    assert_eq!(closed["state"], "closed");
    assert_eq!(closed["closedBy"]["actor"], "mcp_owner");
    assert!(!path(&ready).exists());
    app.shutdown().await;
}
