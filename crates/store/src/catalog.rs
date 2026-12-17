use crate::{Store, now, works};
use agentmux_core::{
    ErrorKind, Fault, Launch, Permissions, Profile, Project, Result, WorkspaceMode, WorkspacePolicy,
};
use anyhow::{Result as DbResult, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::PathBuf;

fn profile_at(
    db: &Connection,
    project: &str,
    profile: &str,
    revision: Option<i64>,
) -> DbResult<Option<(i64, Profile)>> {
    let row = db
        .query_row(
            "SELECT rev, name, executable, argv_json, env_json, secret_refs_json,
                 permissions_json, build_fingerprint, compat_json
                 FROM launch_profiles WHERE project_id=?1
                 AND profile_id=?2 AND (?3 IS NULL OR rev=?3)
                 ORDER BY rev DESC LIMIT 1",
            params![project, profile, revision],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                ))
            },
        )
        .optional()?;
    row.map(
        |(rev, name, exe, args, env, secrets, permissions, fingerprint, compat)| {
            Ok((
                rev,
                Profile {
                    id: profile.into(),
                    name,
                    executable: exe.into(),
                    argv: serde_json::from_str(&args)?,
                    env: serde_json::from_str(&env)?,
                    secret_refs: serde_json::from_str(&secrets)?,
                    permissions: serde_json::from_str(&permissions)?,
                    build_fingerprint: fingerprint,
                    auth_method: serde_json::from_str::<Value>(&compat)?["authMethod"]
                        .as_str()
                        .map(str::to_owned),
                },
            ))
        },
    )
    .transpose()
}
fn save_profile(db: &Connection, project: &str, profile: &Profile) -> DbResult<()> {
    let previous = profile_at(db, project, &profile.id, None)?;
    if previous.as_ref().is_some_and(|(_, saved)| saved == profile) {
        return Ok(());
    }
    let revision = previous.map_or(1, |(rev, _)| rev + 1);
    db.execute(
        "INSERT INTO launch_profiles
         (project_id, profile_id, rev, name, executable, argv_json, cwd_policy_json,
          env_json, secret_refs_json, permissions_json, compat_json, build_fingerprint)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '\"project\"', ?7, ?8, ?9, ?10, ?11)",
        params![
            project,
            profile.id,
            revision,
            profile.name,
            profile.executable.to_str(),
            serde_json::to_string(&profile.argv)?,
            serde_json::to_string(&profile.env)?,
            serde_json::to_string(&profile.secret_refs)?,
            serde_json::to_string(&profile.permissions)?,
            json!({"authMethod":profile.auth_method}).to_string(),
            profile.build_fingerprint,
        ],
    )?;
    Ok(())
}

fn profiles(db: &Connection, project: &str) -> DbResult<Vec<Value>> {
    let mut statement = db.prepare(
        "SELECT profile_id, rev, name, permissions_json FROM launch_profiles AS p
         WHERE project_id=? AND rev=(SELECT max(rev) FROM launch_profiles
         WHERE project_id=p.project_id AND profile_id=p.profile_id) ORDER BY profile_id",
    )?;
    let mut rows = statement.query([project])?;
    let mut profiles = Vec::new();
    while let Some(row) = rows.next()? {
        profiles.push(json!({
            "profileId": row.get::<_, String>(0)?,
            "revision": row.get::<_, i64>(1)?,
            "name": row.get::<_, String>(2)?,
            "permissions": serde_json::from_str::<Permissions>(&row.get::<_, String>(3)?)?,
        }));
    }
    Ok(profiles)
}

fn runnable(project: &Permissions, profile: &Permissions) -> bool {
    project == &Permissions::Default && profile == &Permissions::Default
}

fn agents(db: &Connection, project: &str, policy: &Permissions) -> DbResult<Vec<Value>> {
    let mut statement = db.prepare(
        "SELECT a.id, a.display_name, a.role, a.profile_id, a.profile_rev, a.tags_json, p.permissions_json
         FROM agents a JOIN launch_profiles p
           ON p.project_id=a.project_id AND p.profile_id=a.profile_id AND p.rev=a.profile_rev
         WHERE a.project_id=? AND a.archived_at IS NULL ORDER BY a.display_name, a.id",
    )?;
    let mut rows = statement.query([project])?;
    let mut agents = Vec::new();
    while let Some(row) = rows.next()? {
        let permissions = serde_json::from_str(&row.get::<_, String>(6)?)?;
        let allowed = runnable(policy, &permissions);
        agents.push(json!({
            "agentId": row.get::<_, String>(0)?,
            "name": row.get::<_, String>(1)?,
            "role": row.get::<_, String>(2)?,
            "profileId": row.get::<_, String>(3)?,
            "profileRevision": row.get::<_, i64>(4)?,
            "tags": serde_json::from_str::<Vec<String>>(&row.get::<_, String>(5)?)?,
            "canOpen": allowed,
            "unavailableReason": (!allowed).then_some("this launcher cannot enforce the requested read-only policy"),
        }));
    }
    Ok(agents)
}

impl Store {
    /// Reconcile the configured catalog in one transaction. Historical bindings keep their IDs.
    pub async fn configure(&self, projects: Vec<Project>) -> Result<()> {
        self.write(move |db, _| {
            let timestamp = now();
            db.execute("UPDATE projects SET archived_at=? WHERE archived_at IS NULL", [timestamp])?;
            db.execute("UPDATE agents SET archived_at=? WHERE archived_at IS NULL", [timestamp])?;
            for project in projects {
                db.execute(
                    "INSERT INTO projects(id, name, root_realpath, policy_json, workspace_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(id) DO UPDATE SET name=excluded.name,
                     root_realpath=excluded.root_realpath, policy_json=excluded.policy_json,
                     workspace_json=excluded.workspace_json, archived_at=NULL",
                    params![project.id, project.name, project.root.to_str(), serde_json::to_string(&project.permissions)?, serde_json::to_string(&project.workspace)?, timestamp],
                )?;
                for profile in &project.profiles {
                    save_profile(db, &project.id, profile)?;
                }
                for agent in &project.agents {
                    let (revision, _) = profile_at(db, &project.id, &agent.profile_id, None)?
                        .ok_or_else(|| Fault::invalid("unknown launch profile"))?;
                    let updated = db.execute(
                        "INSERT INTO agents(id, project_id, profile_id, profile_rev, display_name, role, tags_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT(id) DO UPDATE SET profile_id=excluded.profile_id, profile_rev=excluded.profile_rev,
                         display_name=excluded.display_name, role=excluded.role, tags_json=excluded.tags_json, archived_at=NULL
                         WHERE agents.project_id=excluded.project_id",
                        params![agent.id, project.id, agent.profile_id, revision, agent.name, agent.role, serde_json::to_string(&agent.tags)?],
                    )?;
                    ensure!(updated == 1, "agent id already belongs to another project");
                }
            }
            Ok(())
        }).await
    }
    pub async fn list_projects(&self, filter: Option<String>) -> Result<Value> {
        self.read(move |db, _| {
            let mut query = db.prepare(
                "SELECT id, name, policy_json, workspace_json FROM projects
                 WHERE archived_at IS NULL AND (?1 IS NULL OR id=?1) ORDER BY name, id",
            )?;
            let mut rows = query.query([filter])?;
            let mut projects = Vec::new();
            while let Some(row) = rows.next()? {
                let project: String = row.get(0)?;
                let policy = serde_json::from_str(&row.get::<_, String>(2)?)?;
                let workspace: WorkspacePolicy = serde_json::from_str(&row.get::<_, String>(3)?)?;
                let mut modes = vec![WorkspaceMode::Existing];
                if workspace.managed_root.is_some() {
                    modes.push(WorkspaceMode::Managed);
                }
                projects.push(json!({
                    "projectId": project,
                    "name": row.get::<_, String>(1)?,
                    "profiles": profiles(db, &project)?,
                    "agents": agents(db, &project, &policy)?,
                    "workspace": {
                        "defaultMode": workspace.default_mode.unwrap_or(WorkspaceMode::Existing),
                        "modes": modes,
                    },
                }));
            }
            Ok(json!({"projects": projects}))
        })
        .await
    }
    /// The active root and workspace policy of a project, as the daemon configured them.
    pub async fn workspace_policy(&self, project: String) -> Result<(PathBuf, WorkspacePolicy)> {
        self.read(move |db, _| {
            let (root, policy): (String, String) = db
                .query_row(
                    "SELECT root_realpath, workspace_json FROM projects
                     WHERE id=? AND archived_at IS NULL",
                    [&project],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| Fault::missing("project not found"))?;
            Ok((root.into(), serde_json::from_str(&policy)?))
        })
        .await
    }
    /// Every managed workspace root the daemon configures now, across projects.
    pub async fn managed_roots(&self) -> Result<Vec<PathBuf>> {
        self.read(|db, _| {
            let mut query =
                db.prepare("SELECT workspace_json FROM projects WHERE archived_at IS NULL")?;
            let mut rows = query.query([])?;
            let mut roots = Vec::new();
            while let Some(row) = rows.next()? {
                let policy: WorkspacePolicy = serde_json::from_str(&row.get::<_, String>(0)?)?;
                roots.extend(policy.managed_root);
            }
            Ok(roots)
        })
        .await
    }
    /// Check a launch against the policy the daemon holds now. A session opened
    /// directly stays inside the project root. A Work member runs only in the
    /// canonical directory recorded with its Work: an existing one inside the
    /// project root, or a managed one that its Work still owns inside the
    /// configured managed root.
    pub async fn authorize_launch(&self, launch: Launch) -> Result<()> {
        self.read(move |db, dir| {
            let (root, policy, workspace): (String, String, String) = db
                .query_row(
                    "SELECT p.root_realpath, p.policy_json, p.workspace_json FROM projects p
                 JOIN agents a ON a.project_id=p.id
                 WHERE p.id=?1 AND a.id=?2 AND p.archived_at IS NULL AND a.archived_at IS NULL",
                    params![launch.project, launch.agent],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| Fault::missing("project or agent archived or missing"))?;
            let boundary = match &launch.workspace {
                Some(grant) => works::boundary(
                    db,
                    dir,
                    &launch,
                    grant,
                    &root,
                    &serde_json::from_str(&workspace)?,
                )?,
                None => PathBuf::from(root),
            };
            let current_directory = match (&launch.workspace, launch.directory.canonicalize()) {
                (_, Ok(path)) => path,
                (Some(_), Err(e)) => {
                    return Err(Fault::unavailable(format!(
                        "workspace directory is unavailable: {e}"
                    ))
                    .into());
                }
                (None, Err(e)) => return Err(e.into()),
            };
            // A Work's directory is reported when it moved. It is never followed elsewhere.
            let moved = launch.workspace.is_some() && current_directory != launch.directory;
            if moved
                || !current_directory.starts_with(&boundary)
                || !runnable(&serde_json::from_str(&policy)?, &launch.profile.permissions)
            {
                return Err(Fault::new(
                    ErrorKind::Forbidden,
                    "launcher cannot enforce the current project policy for this session",
                )
                .into());
            }
            Ok(())
        })
        .await
    }
    pub async fn launch(&self, project: String, agent: String) -> Result<Launch> {
        self.read(move |db, _| launch(db, &project, &agent)).await
    }
}

pub(crate) fn launch(db: &Connection, project: &str, agent: &str) -> DbResult<Launch> {
    let (root, profile, revision, permissions): (String, String, i64, String) = db
        .query_row(
            "SELECT p.root_realpath, a.profile_id, a.profile_rev, p.policy_json
         FROM projects p JOIN agents a
         ON a.project_id=p.id WHERE p.id=?1
         AND a.id=?2 AND p.archived_at IS NULL
         AND a.archived_at IS NULL",
            params![project, agent],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| Fault::missing("project or agent not found"))?;
    let (_, profile) = profile_at(db, project, &profile, Some(revision))?
        .ok_or_else(|| Fault::conflict("agent profile is not the selected revision"))?;
    if !runnable(&serde_json::from_str(&permissions)?, &profile.permissions) {
        return Err(Fault::new(
            ErrorKind::Forbidden,
            "launcher cannot enforce the current project policy for this session",
        )
        .into());
    }
    Ok(Launch {
        project: project.to_owned(),
        agent: agent.to_owned(),
        directory: root.into(),
        profile,
        revision,
        workspace: None,
    })
}
