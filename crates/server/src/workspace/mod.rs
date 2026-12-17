//! Filesystem and Git effects for Work workspaces. Every call runs outside a
//! SQLite transaction and reports what it finds instead of repairing it.
use agentmux_core::{ErrorKind, Fault, Result};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    io::ErrorKind as IoKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const PROVIDER: &str = "git-worktree";
/// Queries read repository state. Checkout and removal touch every file of a work tree.
const QUERY: Duration = Duration::from_secs(30);
const CHECKOUT: Duration = Duration::from_secs(600);
const CAPTURE: usize = 64 * 1024;
const LISTED_CHANGES: usize = 20;

/// Resolve an existing directory and keep it inside the project. Symlinks are
/// resolved first, so a link inside the project cannot lead out of it.
pub async fn existing(requested: &Path, root: &Path) -> Result<PathBuf> {
    if !requested.is_absolute() {
        return Err(Fault::invalid(
            "workspace path must be absolute on the daemon host",
        ));
    }
    let missing =
        || Fault::invalid("workspace path is not an existing directory on the daemon host");
    let real = fs::canonicalize(requested).await.map_err(|_| missing())?;
    if !real.starts_with(root) {
        return Err(Fault::new(
            ErrorKind::Forbidden,
            "workspace path is outside the project root",
        ));
    }
    if !fs::metadata(&real).await.is_ok_and(|found| found.is_dir()) {
        return Err(missing());
    }
    Ok(real)
}

/// The directory and branch reserved for one Work. Both derive from its identity.
pub fn reservation(managed_root: &Path, work: &str) -> PathBuf {
    managed_root.join(work)
}
fn branch(work: &str) -> String {
    format!("agentmux/work-{work}")
}

struct Finished {
    success: bool,
    stdout: String,
    stderr: String,
}
enum Stopped {
    NotStarted(String),
    TimedOut,
}
async fn capture(mut stream: impl AsyncRead + Unpin) -> Vec<u8> {
    // Keep a bounded prefix and drain the rest so the child can finish.
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    while let Ok(read) = stream.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        let room = CAPTURE.saturating_sub(kept.len());
        kept.extend_from_slice(&buffer[..read.min(room)]);
    }
    kept
}
/// Run Git with a fixed argument vector. No shell is involved, repository
/// hooks stay off and inherited repository overrides are removed, so the
/// command acts on `directory` alone.
async fn git<S: AsRef<OsStr>>(
    directory: &Path,
    args: &[S],
    limit: Duration,
) -> std::result::Result<Finished, Stopped> {
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .arg("-C")
        .arg(directory)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C");
    for inherited in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
    ] {
        command.env_remove(inherited);
    }
    let mut child = command
        .spawn()
        .map_err(|e| Stopped::NotStarted(e.to_string()))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let run = async {
        let (stdout, stderr) = tokio::join!(capture(stdout), capture(stderr));
        (child.wait().await, stdout, stderr)
    };
    // Dropping the unfinished run kills the child.
    let (status, stdout, stderr) = tokio::time::timeout(limit, run)
        .await
        .map_err(|_| Stopped::TimedOut)?;
    Ok(Finished {
        success: status.is_ok_and(|status| status.success()),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}
fn brief(text: &str) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty());
    line.unwrap_or("no diagnostic output")
        .chars()
        .take(300)
        .collect()
}
/// One line of output from a read-only Git query.
async fn query<S: AsRef<OsStr>>(
    directory: &Path,
    args: &[S],
) -> std::result::Result<String, String> {
    match git(directory, args, QUERY).await {
        Ok(done) if done.success => Ok(done.stdout.trim_end_matches(['\n', '\r']).to_owned()),
        Ok(done) => Err(brief(&done.stderr)),
        Err(Stopped::NotStarted(error)) => Err(format!("git could not be started: {error}")),
        Err(Stopped::TimedOut) => Err("git did not answer in time".into()),
    }
}
async fn canonical(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).await.ok()
}
async fn toplevel(directory: &Path) -> std::result::Result<Option<PathBuf>, String> {
    let top = query(directory, &["rev-parse", "--show-toplevel"]).await?;
    Ok(canonical(Path::new(&top)).await)
}
async fn common_dir(directory: &Path) -> std::result::Result<PathBuf, String> {
    let common = query(directory, &["rev-parse", "--git-common-dir"]).await?;
    // Git answers relative to the directory it ran in.
    canonical(&directory.join(common))
        .await
        .ok_or_else(|| "repository metadata directory is unavailable".to_owned())
}
struct Repository {
    common: PathBuf,
    head: String,
}
/// The project root must be the top level of a Git work tree with a commit to check out.
async fn repository(root: &Path) -> std::result::Result<Repository, String> {
    if toplevel(root).await?.as_deref() != Some(root) {
        return Err("project root is not the top level of a Git work tree".into());
    }
    let common = common_dir(root).await?;
    let head = query(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .await
        .ok()
        .filter(|id| id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "project repository has no commit to check out".to_owned())?;
    Ok(Repository { common, head })
}
async fn managed_root(root: &Path) -> std::result::Result<(), String> {
    let real = canonical(root).await;
    if real.as_deref() != Some(root) || !fs::metadata(root).await.is_ok_and(|m| m.is_dir()) {
        return Err("managed workspace root is unavailable or was replaced".into());
    }
    Ok(())
}
/// Refuse a managed Work before anything is recorded when its provider cannot serve it.
pub async fn available(root: &Path, managed: &Path) -> Result<()> {
    let unavailable =
        |e: String| Fault::unavailable(format!("managed workspace provider is unavailable: {e}"));
    managed_root(managed).await.map_err(unavailable)?;
    repository(root).await.map(drop).map_err(unavailable)
}

/// Why a reservation did not become a usable directory. An uncertain failure
/// may have left a directory behind, which is reported and never adopted.
pub struct Failure {
    pub uncertain: bool,
    pub reason: String,
}
/// Prepare an independent checkout of the project's current commit at the
/// reserved path. The returned record is what later proves the directory
/// belongs to this Work.
pub async fn provision(
    root: &Path,
    managed: &Path,
    work: &str,
    path: &Path,
) -> std::result::Result<Value, Failure> {
    let definite = |reason: String| Failure {
        uncertain: false,
        reason,
    };
    let uncertain = |reason: String| Failure {
        uncertain: true,
        reason,
    };
    managed_root(managed).await.map_err(definite)?;
    if path.parent() != Some(managed) {
        return Err(definite(
            "reservation is not a direct child of the managed root".into(),
        ));
    }
    match fs::symlink_metadata(path).await {
        Err(e) if e.kind() == IoKind::NotFound => {}
        Ok(_) => return Err(definite("reserved directory already exists".into())),
        Err(e) => return Err(definite(format!("reserved directory is unavailable: {e}"))),
    }
    let repository = repository(root).await.map_err(definite)?;
    let branch = branch(work);
    // The path is absolute and the commit is a full object name, so neither reads as an option.
    let arguments: [&OsStr; 6] = [
        "worktree".as_ref(),
        "add".as_ref(),
        "-b".as_ref(),
        branch.as_ref(),
        path.as_os_str(),
        repository.head.as_ref(),
    ];
    match git(root, &arguments, CHECKOUT).await {
        Ok(done) if done.success => {}
        Ok(done) => {
            // Git removes what it created when it fails. Anything left is reported, not deleted.
            let left = !matches!(
                fs::symlink_metadata(path).await,
                Err(e) if e.kind() == IoKind::NotFound
            );
            return Err(Failure {
                uncertain: left,
                reason: format!("git worktree add failed: {}", brief(&done.stderr)),
            });
        }
        Err(Stopped::NotStarted(error)) => {
            return Err(definite(format!("git could not be started: {error}")));
        }
        Err(Stopped::TimedOut) => {
            return Err(uncertain("git worktree add did not finish in time".into()));
        }
    }
    // The reservation is bound only to a real work tree of this repository at this exact path.
    let found = fs::symlink_metadata(path)
        .await
        .map_err(|e| uncertain(format!("prepared directory is unavailable: {e}")))?;
    let real = canonical(path).await;
    if !found.is_dir() || real.as_deref() != Some(path) || !path.starts_with(managed) {
        return Err(uncertain(
            "prepared directory is not a real directory inside the managed root".into(),
        ));
    }
    let top = toplevel(path).await.map_err(uncertain)?;
    let common = common_dir(path).await.map_err(uncertain)?;
    if top.as_deref() != Some(path) || common != repository.common {
        return Err(uncertain(
            "prepared directory is not a work tree of the project repository".into(),
        ));
    }
    Ok(json!({
        "provider": PROVIDER,
        "root": managed,
        "repository": root,
        "commonDir": repository.common,
        "branch": branch,
        "baseCommit": repository.head,
        "device": found.dev(),
        "inode": found.ino(),
    }))
}

pub enum Verdict {
    /// The directory is the checkout recorded for the Work and removing it loses nothing.
    /// Files that Git ignores count as content, because only this checkout holds them.
    Clean(Value),
    /// The directory stays. The reason is missing, replaced, foreign, dirty or unverified.
    Keep {
        reason: &'static str,
        evidence: Value,
    },
}
fn keep(reason: &'static str, path: &Path, detail: impl Into<String>) -> Verdict {
    Verdict::Keep {
        reason,
        evidence: json!({"path":path,"detail":detail.into()}),
    }
}
/// Decide whether a managed directory may be removed. `owner` is the record
/// written at provisioning. `root` and `managed` are the project's current
/// configuration, which must still grant the directory.
pub async fn inspect(owner: &Value, path: &Path, root: &Path, managed: Option<&Path>) -> Verdict {
    let recorded = |field: &str| owner[field].as_str().map(str::to_owned);
    let (Some(granted), Some(common), Some(base), Some(branch)) = (
        recorded("root"),
        recorded("commonDir"),
        recorded("baseCommit"),
        recorded("branch"),
    ) else {
        return keep("unverified", path, "ownership record is incomplete");
    };
    if owner["provider"] != PROVIDER {
        return keep(
            "unverified",
            path,
            "ownership record names another provider",
        );
    }
    let Some(managed) = managed.filter(|root| *root == Path::new(&granted)) else {
        return keep(
            "foreign",
            path,
            "project no longer configures the managed root that owns this directory",
        );
    };
    if managed_root(managed).await.is_err() || path.parent() != Some(managed) {
        return keep(
            "foreign",
            path,
            "directory is not a direct child of the configured managed root",
        );
    }
    let found = match fs::symlink_metadata(path).await {
        Ok(found) => found,
        Err(e) if e.kind() == IoKind::NotFound => {
            return keep("missing", path, "directory no longer exists");
        }
        Err(e) => return keep("unverified", path, format!("directory is unavailable: {e}")),
    };
    if !found.is_dir()
        || owner["device"].as_u64() != Some(found.dev())
        || owner["inode"].as_u64() != Some(found.ino())
        || canonical(path).await.as_deref() != Some(path)
    {
        return keep(
            "replaced",
            path,
            "directory is not the one provisioned for this Work",
        );
    }
    match toplevel(path).await {
        Ok(top) if top.as_deref() == Some(path) => {}
        Ok(_) => {
            return keep(
                "foreign",
                path,
                "directory is not the top level of a work tree",
            );
        }
        Err(e) => return keep("unverified", path, format!("work tree cannot be read: {e}")),
    }
    let current = match (common_dir(path).await, common_dir(root).await) {
        (Ok(own), Ok(project)) => (own, project),
        (Err(e), _) | (_, Err(e)) => {
            return keep(
                "unverified",
                path,
                format!("repository cannot be read: {e}"),
            );
        }
    };
    if current.0 != Path::new(&common) || current.1 != Path::new(&common) {
        return keep(
            "foreign",
            path,
            "directory belongs to a repository other than the project's",
        );
    }
    // Commits stay reachable through a branch. A detached commit would be lost with its work tree.
    let head = match query(path, &["symbolic-ref", "--quiet", "HEAD"]).await {
        Ok(reference) => reference,
        Err(_) => {
            let Ok(commit) =
                query(path, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).await
            else {
                return keep("unverified", path, "checked out commit cannot be read");
            };
            if commit != base {
                let held = query(
                    path,
                    &[
                        "for-each-ref",
                        "--count=1",
                        "--contains",
                        commit.as_str(),
                        "refs/heads",
                        "refs/tags",
                        "refs/remotes",
                    ],
                )
                .await;
                match held {
                    Ok(reference) if !reference.is_empty() => {}
                    Ok(_) => {
                        return Verdict::Keep {
                            reason: "dirty",
                            evidence: json!({"path":path,"unreferencedCommit":commit,
                                "detail":"checked out commit is not reachable from a branch or tag"}),
                        };
                    }
                    Err(e) => {
                        return keep(
                            "unverified",
                            path,
                            format!("references cannot be read: {e}"),
                        );
                    }
                }
            }
            commit
        }
    };
    let status = git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=traditional",
            "--ignore-submodules=none",
        ],
        QUERY,
    )
    .await;
    let changes = match status {
        Ok(done) if done.success => done.stdout,
        Ok(done) => {
            return keep(
                "unverified",
                path,
                format!("status cannot be read: {}", brief(&done.stderr)),
            );
        }
        Err(_) => return keep("unverified", path, "status cannot be read"),
    };
    if !changes.is_empty() {
        let lines = changes.lines().collect::<Vec<_>>();
        return Verdict::Keep {
            reason: "dirty",
            evidence: json!({
                "path": path,
                "detail": "work tree has uncommitted, untracked or ignored files",
                "changes": lines.iter().take(LISTED_CHANGES).collect::<Vec<_>>(),
                "listedAll": lines.len() <= LISTED_CHANGES && changes.len() < CAPTURE,
            }),
        };
    }
    Verdict::Clean(json!({"path":path,"provider":PROVIDER,"head":head,"branch":branch}))
}

/// Remove a verified checkout through Git. Force is never used, so Git itself
/// refuses a work tree that gained tracked or untracked changes after the check.
/// Git does not guard ignored files. The inspection before this call does.
pub async fn remove(root: &Path, path: &Path, owner: &Value) -> std::result::Result<Value, Value> {
    let failed = |detail: String| json!({"path":path,"provider":PROVIDER,"detail":detail});
    let arguments: [&OsStr; 3] = ["worktree".as_ref(), "remove".as_ref(), path.as_os_str()];
    match git(root, &arguments, CHECKOUT).await {
        Ok(done) if done.success => {}
        Ok(done) => {
            return Err(failed(format!(
                "git worktree remove failed: {}",
                brief(&done.stderr)
            )));
        }
        Err(Stopped::NotStarted(error)) => {
            return Err(failed(format!("git could not be started: {error}")));
        }
        Err(Stopped::TimedOut) => {
            return Err(failed("git worktree remove did not finish in time".into()));
        }
    }
    if !matches!(fs::symlink_metadata(path).await, Err(e) if e.kind() == IoKind::NotFound) {
        return Err(failed("directory still exists after removal".into()));
    }
    // The Work's own branch carries nothing while it still points at its base commit.
    let branch = owner["branch"].as_str().unwrap_or_default();
    let base = owner["baseCommit"].as_str().unwrap_or_default();
    let reference = format!("refs/heads/{branch}");
    let disposition = if !branch.starts_with("agentmux/work-") {
        "kept"
    } else {
        match query(
            root,
            &["rev-parse", "--verify", "--quiet", reference.as_str()],
        )
        .await
        {
            Ok(tip) if tip == base => match git(root, &["branch", "-d", branch], QUERY).await {
                Ok(done) if done.success => "deleted",
                _ => "kept",
            },
            Ok(_) => "kept",
            Err(_) => "absent",
        }
    };
    Ok(json!({"path":path,"provider":PROVIDER,"branch":branch,"branchDisposition":disposition}))
}
