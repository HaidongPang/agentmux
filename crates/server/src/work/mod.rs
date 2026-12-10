//! Work creation, closure and managed workspace cleanup. Git and filesystem
//! effects run between short store transactions and never inside one.
mod result;

use crate::{
    application::Application,
    contract::{
        CreateSessionSubmissionInput, CreateWorkEntryInput, CreateWorkInput, WorkspaceSelection,
    },
    workspace::{self, Verdict},
};
use agentmux_core::persistence::{
    CleanupTarget, EntryRequest, MemberGrant, MemberOpen, NewWork, WorkTreeRequest,
};
use agentmux_core::{
    ErrorKind, Fault, Identity, Launch, Result, WorkspaceGrant, WorkspaceMode, validate_key,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

/// How often closed managed Works are checked for a workspace that became reclaimable.
const SWEEP: Duration = Duration::from_secs(5);

/// Marks one Work as being reclaimed until the pass ends.
struct Turn<'a> {
    works: &'a Mutex<HashSet<String>>,
    work: &'a str,
}
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.works.lock().unwrap().remove(self.work);
    }
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

struct WorkDirectory {
    root: PathBuf,
    path: PathBuf,
    managed: Option<PathBuf>,
    mode: WorkspaceMode,
    retention_ms: i64,
}

impl Application {
    /// The first input must be a prompt some supported protocol version accepts.
    /// The negotiated version checks it again when the member is active.
    fn validate_content(&self, key: &str, content: &[Value]) -> Result<()> {
        if content.is_empty() {
            return Err(Fault::invalid("content must contain at least one block"));
        }
        self.backends.validate_work_input(key, content)
    }

    /// Record a Work with its workspace, then launch its one member there. The
    /// request key owns the Work and its first input, so a retry observes the
    /// original Work and delivers nothing twice.
    pub(crate) async fn create_work(
        &self,
        input: CreateWorkInput,
        actor: Identity,
    ) -> Result<Value> {
        self.create_work_scoped(input, actor, None).await
    }

    pub(crate) async fn create_work_scoped(
        &self,
        input: CreateWorkInput,
        actor: Identity,
        event_assignment: Option<String>,
    ) -> Result<Value> {
        if input.tree.is_some() && input.agent_id.is_some() {
            return Err(Fault::invalid("select an agent or a tree"));
        }
        if input.content.is_some() && input.tree.is_none() && input.agent_id.is_none() {
            return Err(Fault::invalid("initial input needs a member"));
        }
        validate_key(&input.request_key)?;
        if let Some(content) = &input.content {
            self.validate_content(&input.request_key, content)?;
        }
        let mut params = json!({
            "projectId": input.project_id,
            "agentId": input.agent_id,
            "workspace": input.workspace,
            "content": input.content,
        });
        if let Some(tree) = &input.tree {
            params["tree"] = serde_json::to_value(tree).expect("TreeSpec serializes");
        }
        // An unchanged retry uses the original binding even if the project directory changed.
        if event_assignment.is_none()
            && let Some(work) = self
                .store
                .existing_work(
                    input.project_id.clone(),
                    input.request_key.clone(),
                    params.clone(),
                )
                .await?
        {
            return Ok(work);
        }
        let plan = input.tree.map(|tree| tree.normalize()).transpose()?;
        let id = agentmux_core::id();
        let directory = self
            .work_directory(&input.project_id, &id, input.workspace)
            .await?;
        if let Some(agent) = input.agent_id {
            let mut launch = self.store.launch(input.project_id, agent).await?;
            self.store.authorize_launch(launch.clone()).await?;
            launch.directory = directory.path.clone();
            launch.workspace = Some(WorkspaceGrant {
                work_id: id.clone(),
                mode: directory.mode,
            });
            let registration = self
                .store
                .register_work(NewWork {
                    id,
                    launch: launch.clone(),
                    key: input.request_key,
                    params,
                    content: input.content,
                    retention_ms: directory.retention_ms,
                    actor,
                })
                .await?;
            if registration.fresh {
                if let Some(member) = registration.member {
                    self.open_batch(vec![member]);
                } else {
                    self.prepare(&registration.work, &directory, Some(launch))
                        .await;
                }
            }
            return self.store.work(registration.work).await;
        }
        let registration = self
            .store
            .register_tree_work(WorkTreeRequest {
                id,
                project: input.project_id,
                key: input.request_key,
                params,
                mode: directory.mode,
                directory: directory
                    .path
                    .to_str()
                    .ok_or_else(|| Fault::invalid("workspace path must be valid UTF-8"))?
                    .into(),
                retention_ms: directory.retention_ms,
                plan,
                content: input.content,
                actor,
                event_assignment,
            })
            .await?;
        if registration.fresh {
            self.open_batch(registration.opens);
            self.prepare(&registration.work, &directory, None).await;
        }
        self.store.work(registration.work).await
    }

    async fn work_directory(
        &self,
        project: &str,
        id: &str,
        selection: Option<WorkspaceSelection>,
    ) -> Result<WorkDirectory> {
        let (root, policy) = self.store.workspace_policy(project.into()).await?;
        let mode = selection
            .as_ref()
            .map(|selection| selection.mode)
            .or(policy.default_mode)
            .unwrap_or(WorkspaceMode::Existing);
        let requested = selection.and_then(|selection| selection.path);
        let (path, managed) = match mode {
            WorkspaceMode::Existing => {
                let path = workspace::existing(
                    requested.as_deref().map(Path::new).unwrap_or(&root),
                    &root,
                )
                .await?;
                if self
                    .store
                    .managed_roots()
                    .await?
                    .iter()
                    .any(|managed| path.starts_with(managed))
                {
                    return Err(Fault::new(
                        ErrorKind::Forbidden,
                        "workspace path belongs to a managed workspace root",
                    ));
                }
                (path, None)
            }
            WorkspaceMode::Managed => {
                if requested.is_some() {
                    return Err(Fault::invalid("a managed workspace takes no path"));
                }
                let managed = policy.managed_root.ok_or_else(|| {
                    Fault::new(
                        ErrorKind::Forbidden,
                        "project does not configure managed workspaces",
                    )
                })?;
                workspace::available(&root, &managed).await?;
                (workspace::reservation(&managed, id), Some(managed))
            }
        };
        let retention_ms = i64::try_from(policy.retention_seconds.saturating_mul(1000))
            .map_err(|_| Fault::internal("workspace retention is out of range"))?;
        Ok(WorkDirectory {
            root,
            path,
            managed,
            mode,
            retention_ms,
        })
    }

    pub(crate) fn open_batch(&self, opens: Vec<MemberOpen>) {
        for (session, operation) in opens {
            self.backends.open(session, operation);
        }
    }

    /// Provision a reserved directory before opening any of its members.
    async fn prepare(&self, work: &str, directory: &WorkDirectory, single: Option<Launch>) {
        let Some(managed) = &directory.managed else {
            return;
        };
        let (state, reason) =
            match workspace::provision(&directory.root, managed, work, &directory.path).await {
                Ok(owner) => {
                    let bound = if let Some(launch) = single {
                        self.store
                            .bind_work(work.into(), launch, owner)
                            .await
                            .map(|member| member.into_iter().collect())
                    } else {
                        self.store.bind_tree_work(work.into(), owner).await
                    };
                    match bound {
                        Ok(opens) => {
                            self.open_batch(opens);
                            return;
                        }
                        Err(error) => (
                            "unknown",
                            format!("prepared directory was not recorded: {error}"),
                        ),
                    }
                }
                Err(error) => (
                    if error.uncertain { "unknown" } else { "failed" },
                    error.reason,
                ),
            };
        if let Err(error) = self.store.fail_workspace(work.into(), state, reason).await {
            tracing::error!(work=%work,error=%error,"workspace outcome was not recorded");
        }
    }

    pub(crate) async fn append_entry(
        &self,
        input: CreateWorkEntryInput,
        actor: Identity,
    ) -> Result<Value> {
        self.validate_content(&input.request_key, &input.content)?;
        let registration = self
            .store
            .append_entry(EntryRequest {
                work: input.work_id,
                key: input.request_key,
                recipients: input.recipients,
                content: input.content.clone(),
                actor,
            })
            .await?;
        for target in registration.dispatch {
            self.queue_delivery(target, input.content.clone());
        }
        Ok(registration.receipt)
    }

    pub(crate) fn queue_delivery(
        &self,
        target: agentmux_core::persistence::Dispatch,
        content: Vec<Value>,
    ) {
        let input = CreateSessionSubmissionInput {
            session_id: target.session,
            request_key: target.key,
            content,
        };
        let backends = self.backends.clone();
        tokio::spawn(async move {
            backends.deliver_entry(input, target.operation).await;
        });
    }

    /// End intake for a Work. A user-owned directory is left alone. A managed
    /// one is reclaimed now if it can be, and an explicit close retries a
    /// cleanup that an earlier check held back.
    pub(crate) async fn close_work(
        &self,
        work: String,
        actor: Identity,
        member: Option<MemberGrant>,
    ) -> Result<Value> {
        let closed = self
            .store
            .close_work_as(work.clone(), actor, member)
            .await?;
        if closed["workspace"]["mode"] != "managed" {
            return Ok(closed);
        }
        if let Err(error) = self.reclaim(&work, true).await {
            tracing::warn!(work=%work,error=%error,"workspace cleanup could not be decided");
        }
        self.store.work(work).await
    }
    /// Decide what happens to the managed directory of a closed Work and record
    /// the decision with its evidence. Only a checkout that is verified as this
    /// Work's, released by its backend and clean is removed.
    async fn reclaim(&self, work: &str, requested: bool) -> Result<()> {
        // One pass decides for a Work at a time. A concurrent caller reads that decision.
        if !self.reclaiming.lock().unwrap().insert(work.to_owned()) {
            return Ok(());
        }
        let _turn = Turn {
            works: &self.reclaiming,
            work,
        };
        let Some(target) = self.store.cleanup_target(work.into()).await? else {
            return Ok(());
        };
        if target.state == "blocked" && !requested {
            return Ok(());
        }
        // Every member, even a retired one, can still hold the directory.
        let gates = target
            .sessions
            .iter()
            .map(|session| self.backends.try_hold(session))
            .collect::<Option<Vec<_>>>();
        let Some(target) = self.store.cleanup_target(work.into()).await? else {
            return Ok(());
        };
        let mut busy = gates
            .as_ref()
            .is_none_or(|held| held.len() != target.sessions.len());
        for session in &target.sessions {
            busy |= self.backends.is_live(session).await;
        }
        let (state, reason, evidence) = self.decide(work, &target, busy).await?;
        let unchanged =
            state == "pending" && state == target.state && Some(reason) == target.reason.as_deref();
        if !unchanged {
            self.store
                .record_cleanup(work.into(), state, reason.into(), evidence)
                .await?;
        }
        Ok(())
    }
    async fn decide(
        &self,
        work: &str,
        target: &CleanupTarget,
        busy: bool,
    ) -> Result<(&'static str, &'static str, Value)> {
        let path = &target.path;
        let Some(owner) = target
            .owner
            .as_ref()
            .filter(|_| target.workspace_state == "ready")
        else {
            // Without an ownership record there is no directory the daemon may touch.
            return Ok(match target.workspace_state.as_str() {
                "reserved" => ("pending", "provisioning", json!({"reservedPath":path})),
                "failed" => ("retained", "not_provisioned", json!({"reservedPath":path})),
                _ => (
                    "retained",
                    "unverified",
                    json!({"reservedPath":path,
                        "detail":"provisioning did not finish, so nothing at this path is treated as the Work's"}),
                ),
            });
        };
        if now() < target.due_at {
            return Ok((
                "pending",
                "retention",
                json!({"path":path,"dueAt":target.due_at}),
            ));
        }
        if busy || target.in_use {
            return Ok((
                "pending",
                "active",
                json!({"path":path,"sessionId":target.session,"sessionIds":target.sessions}),
            ));
        }
        if !target.exit_observed {
            return Ok((
                "blocked",
                "unverified",
                json!({"path":path,"sessionId":target.session,"sessionIds":target.sessions,
                    "detail":"a backend process was started in this directory and the daemon did not observe it exit"}),
            ));
        }
        let (root, policy) = match self.store.workspace_policy(target.project.clone()).await {
            Ok(configured) => configured,
            Err(error) => {
                return Ok((
                    "blocked",
                    "foreign",
                    json!({"path":path,"detail":format!("project is not configured: {error}")}),
                ));
            }
        };
        let verified = match workspace::inspect(owner, path, &root, policy.managed_root.as_deref())
            .await
        {
            Verdict::Clean(verified) => verified,
            // A removal that was already under way when the daemon stopped has finished.
            Verdict::Keep {
                reason: "missing", ..
            } if target.state == "removing" => {
                return Ok((
                    "removed",
                    "clean",
                    json!({"path":path,"detail":"removal finished before the daemon restarted"}),
                ));
            }
            Verdict::Keep { reason, evidence } => return Ok(("blocked", reason, evidence)),
        };
        // Record the intent first. From here the directory no longer authorizes a launch.
        if !self
            .store
            .record_cleanup(work.into(), "removing", "verified".into(), verified)
            .await?
        {
            return Err(Fault::conflict("work no longer awaits cleanup"));
        }
        Ok(match workspace::remove(&root, path, owner).await {
            Ok(removed) => ("removed", "clean", removed),
            Err(failure) => ("blocked", "provider_failed", failure),
        })
    }
    /// Retry every closed managed Work whose directory is still waiting for a decision.
    pub async fn sweep(&self) {
        let due = match self.store.cleanup_due().await {
            Ok(due) => due,
            Err(error) => {
                tracing::warn!(error=%error,"workspace cleanup scan failed");
                return;
            }
        };
        for work in due {
            if let Err(error) = self.reclaim(&work, false).await {
                tracing::warn!(work=%work,error=%error,"workspace cleanup could not be decided");
            }
        }
    }
    /// Run the cleanup pass until the daemon stops.
    pub async fn maintain(&self, stop: CancellationToken) {
        let mut tick = tokio::time::interval(SWEEP);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tick.tick() => self.sweep().await,
            }
        }
    }
}
