use super::{Mcp, Paths, base_url};
use agentmux_core::{Project, WorkspaceMode};
use agentmux_server::Subscription;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use url::Url;

const MAX_RETENTION_SECONDS: u64 = 10 * 366 * 24 * 60 * 60;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DaemonConfig {
    pub server: Server,
    pub tls: Option<Tls>,
    pub mcp: Mcp,
    pub projects: Vec<Project>,
    pub subscriptions: Vec<Subscription>,
}
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    pub socket_path: Option<PathBuf>,
    pub listen: Vec<Url>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}
impl DaemonConfig {
    pub fn read(paths: &Paths, explicit: Option<&Path>, listen: Vec<Url>) -> Result<Self> {
        let (mut cfg, base) = paths.load::<Self>("daemon.toml", explicit)?;
        let mut subscription_ids = HashSet::new();
        for subscription in &mut cfg.subscriptions {
            ensure!(
                cfg.projects
                    .iter()
                    .any(|project| project.id == subscription.project),
                "subscription project does not exist"
            );
            ensure!(
                !subscription.id.trim().is_empty()
                    && !subscription.source.trim().is_empty()
                    && !subscription.event_type.trim().is_empty(),
                "subscription id, source and type are required"
            );
            ensure!(
                subscription_ids.insert((subscription.project.clone(), subscription.id.clone())),
                "duplicate subscription id in project"
            );
            ensure!(
                subscription
                    .correlation_key
                    .as_ref()
                    .is_none_or(|key| !key.trim().is_empty()),
                "subscription correlation key cannot be empty"
            );
            ensure!(
                !subscription.tree_spec.as_os_str().is_empty(),
                "subscription TreeSpec path is required"
            );
            subscription.tree_spec = base.join(&subscription.tree_spec);
        }

        if !listen.is_empty() {
            cfg.server.listen = listen;
        }
        cfg.server.socket_path = Some(
            cfg.server
                .socket_path
                .take()
                .map(|p| base.join(p))
                .unwrap_or_else(|| paths.socket()),
        );
        for url in &cfg.server.listen {
            base_url(url)?;
            ensure!(url.path() == "/", "daemon listener must have a root path");
            ensure!(
                url.scheme() != "https" || cfg.tls.is_some(),
                "HTTPS listener requires tls.cert_file and tls.key_file"
            );
        }
        if let Some(tls) = &mut cfg.tls {
            tls.cert_file = base.join(&tls.cert_file);
            tls.key_file = base.join(&tls.key_file);
        }
        let mut projects = HashSet::new();
        let mut agents = HashSet::new();
        for project in &mut cfg.projects {
            ensure!(
                !project.id.is_empty() && projects.insert(project.id.clone()),
                "duplicate or empty project id"
            );
            project.root = base
                .join(&project.root)
                .canonicalize()
                .context("project root")?;
            ensure!(project.root.is_dir(), "project root must be a directory");
            let policy = &mut project.workspace;
            if let Some(managed) = &mut policy.managed_root {
                *managed = base
                    .join(&*managed)
                    .canonicalize()
                    .context("project managed workspace root")?;
                ensure!(
                    managed.is_dir() && managed.to_str().is_some(),
                    "managed workspace root must be a directory with a UTF-8 path"
                );
            }
            ensure!(
                policy.default_mode != Some(WorkspaceMode::Managed)
                    || policy.managed_root.is_some(),
                "workspace.default_mode \"managed\" requires workspace.managed_root"
            );
            ensure!(
                policy.retention_seconds <= MAX_RETENTION_SECONDS,
                "workspace.retention_seconds cannot exceed ten years"
            );
            let mut profiles = HashSet::new();
            for profile in &mut project.profiles {
                ensure!(
                    !profile.id.is_empty() && profiles.insert(profile.id.clone()),
                    "duplicate or empty profile id"
                );
                if profile.executable.components().count() > 1 {
                    profile.executable = base.join(&profile.executable);
                }
                ensure!(
                    !profile.executable.as_os_str().is_empty(),
                    "missing agent executable"
                );
            }
            for agent in &project.agents {
                ensure!(
                    !agent.id.is_empty() && agents.insert(agent.id.clone()),
                    "duplicate or empty agent id"
                );
                ensure!(
                    profiles.contains(&agent.profile_id),
                    "unknown profile {}",
                    agent.profile_id
                );
            }
        }
        // A managed root is space the daemon reclaims. It never holds a project, its own or another.
        let mut managed = cfg
            .projects
            .iter()
            .filter_map(|project| project.workspace.managed_root.as_ref());
        ensure!(
            managed.all(|managed| !cfg.projects.iter().any(|p| p.root.starts_with(managed))),
            "managed workspace root cannot contain a project root"
        );
        Ok(cfg)
    }
}
