mod event;
mod render;
mod session;
mod tree;
mod work;

use event::EventCommands;
use tree::TreeCommands;
use work::{EntryCommands, MessageCommands, WorkCommands};

use crate::{
    config::secrets,
    config::{ClientConfig, Format, Paths},
    contract::*,
    management::{DeviceOperation, Endpoint, ManagementApi},
    mcp,
    remote::Remote,
};
use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use render::render;
use serde_json::json;
use session::Session;
use std::{
    io::{self, Read},
    path::PathBuf,
    sync::Arc,
};
use url::Url;

#[derive(Parser)]
#[command(
    name = "agentmux",
    version,
    about = "Manage persistent ACP agent sessions",
    arg_required_else_help = true
)]
pub struct Options {
    /// Read this role's TOML configuration.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Connect to a remote management endpoint.
    #[arg(long, global = true, conflicts_with = "socket")]
    host: Option<Url>,
    /// Connect to this local Unix socket.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Run the daemon and its configured listeners.
    Daemon {
        #[arg(long)]
        listen: Vec<Url>,
    },
    /// Publish the selected daemon as an MCP server.
    Mcp {
        #[arg(long, conflicts_with = "stdio")]
        listen: Option<String>,
        #[arg(long)]
        stdio: bool,
        #[arg(long,hide=true,conflicts_with_all=["listen","host","config"])]
        member: bool,
    },
    /// Discover configured projects and their agents.
    #[command(subcommand)]
    Project(ProjectCommands),
    /// Create, inspect and close Works.
    #[command(subcommand)]
    Work(WorkCommands),
    /// Inspect and edit a Work's Agent tree.
    #[command(subcommand)]
    Tree(TreeCommands),
    /// Submit and observe addressed Work input.
    #[command(subcommand)]
    Entry(EntryCommands),
    /// Send and inspect addressed member messages.
    #[command(subcommand)]
    Message(MessageCommands),
    /// Submit or trace normalized project events.
    #[command(subcommand)]
    Event(EventCommands),
    /// Open, observe and control agent sessions.
    #[command(subcommand)]
    Session(Session),
    /// Look up an input and its delivery evidence.
    #[command(subcommand)]
    Submission(Submission),
    /// Find and answer pending agent requests.
    #[command(subcommand)]
    Interaction(Interaction),
    /// Pair and revoke devices owned by this user.
    #[command(subcommand)]
    Device(Device),
}
#[derive(Args)]
struct ProjectFilterArgs {
    #[arg(long)]
    project: Option<String>,
}
#[derive(Subcommand)]
enum ProjectCommands {
    List(ProjectFilterArgs),
}
#[derive(Subcommand)]
enum Submission {
    Create {
        session: String,
        #[arg(long, required_unless_present = "content", conflicts_with = "content")]
        text: Option<String>,
        #[arg(long, value_name = "JSON")]
        content: Option<String>,
        #[arg(long)]
        request_key: Option<String>,
    },
    Get {
        submission: String,
    },
}
#[derive(Subcommand)]
enum Interaction {
    List {
        #[arg(long)]
        project: String,
    },
    Answer {
        interaction: String,
        #[arg(long)]
        option: Option<String>,
        #[arg(long, value_name = "JSON")]
        data: Option<String>,
    },
}
#[derive(Subcommand)]
enum Device {
    Create {
        #[arg(long)]
        name: String,
    },
    List,
    Import {
        #[arg(long)]
        stdin: bool,
    },
    Revoke {
        device: String,
    },
}
fn read_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Result<T> {
    let content = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_slice(&content).with_context(|| format!("parse {}", path.display()))
}

fn key(provided: Option<String>) -> String {
    provided.unwrap_or_else(|| {
        let key = agentmux_core::id();
        eprintln!("request key: {key}");
        key
    })
}
pub enum Invocation {
    Daemon(DaemonOptions),
    Client(Box<ClientCommand>),
}

pub struct DaemonOptions {
    pub config: Option<PathBuf>,
    pub listen: Vec<Url>,
}

pub struct ClientCommand(Options);

impl Options {
    pub fn invocation(self) -> Result<Invocation> {
        if let Command::Daemon { listen } = self.command {
            ensure!(
                self.host.is_none() && self.socket.is_none(),
                "--host and --socket select a client connection"
            );
            return Ok(Invocation::Daemon(DaemonOptions {
                config: self.config,
                listen,
            }));
        }
        Ok(Invocation::Client(Box::new(ClientCommand(self))))
    }
}

impl ClientCommand {
    pub async fn run(self) -> Result<()> {
        let Options {
            config,
            host,
            socket,
            json,
            command,
        } = self.0;
        if matches!(command, Command::Mcp { member: true, .. }) {
            let socket = socket.context("member MCP requires a local Unix socket")?;
            let token = std::env::var(mcp::MEMBER_TOKEN_ENV)
                .context("member MCP requires a membership credential")?;
            let remote = Arc::new(Remote::for_member(socket, token)?);
            return crate::mcp::McpServer::member(remote).await?.stdio().await;
        }
        let paths = Paths::discover()?;
        let cfg = ClientConfig::read(&paths, config.as_deref(), host, socket)?;
        let json = json || cfg.cli.output == Format::Json;
        if let Command::Device(Device::Import { stdin }) = command {
            let url = cfg
                .daemon
                .host
                .as_ref()
                .context("device import requires an HTTP(S) daemon")?;
            let token = if stdin {
                let mut t = String::new();
                io::stdin().take(4097).read_to_string(&mut t)?;
                t.trim_end_matches(['\n', '\r']).to_owned()
            } else {
                rpassword::prompt_password("Device token: ")?
            };
            ensure!(
                !token.is_empty() && token.len() <= 4096,
                "invalid device token"
            );
            let client = Remote::new(&cfg.daemon, Some(token.clone()))?;
            client.info().await?;
            let reference = cfg
                .daemon
                .credential_ref
                .clone()
                .unwrap_or_else(|| secrets::default_ref(url));
            secrets::save_device(url, &reference, &token)?;
            render(&json!({"host":url,"credentialRef":reference}), json);
            return Ok(());
        }
        let remote: Endpoint = Arc::new(Remote::new(&cfg.daemon, None)?);
        let action = match command {
            Command::Daemon { .. } | Command::Device(Device::Import { .. }) => unreachable!(),
            Command::Mcp {
                listen,
                stdio,
                member: _,
            } => {
                return mcp::relay(
                    remote,
                    &cfg.mcp,
                    if stdio {
                        None
                    } else {
                        listen.as_deref().or(cfg.mcp.listen.as_deref())
                    },
                )
                .await;
            }
            Command::Device(d) => {
                let r = match d {
                    Device::Create { name } => {
                        remote.device(DeviceOperation::Create { name }).await?
                    }
                    Device::List => remote.device(DeviceOperation::List).await?,
                    Device::Revoke { device } => {
                        remote
                            .device(DeviceOperation::Revoke { id: device })
                            .await?
                    }
                    Device::Import { .. } => unreachable!(),
                };
                render(&r, json);
                return Ok(());
            }
            Command::Project(ProjectCommands::List(v)) => Action::ListProjects(ProjectFilter {
                project_id: v.project,
            }),
            Command::Work(work) => work.action(cfg.daemon.host.is_none())?,
            Command::Message(message) => message.action(),
            Command::Tree(tree) => tree.action()?,
            Command::Entry(entry) => entry.action()?,
            Command::Event(event) => event.action()?,
            Command::Session(session) => return session.run(remote.as_ref(), json).await,
            Command::Submission(Submission::Create {
                session,
                text,
                content,
                request_key,
            }) => {
                let blocks = match content {
                    Some(data) => serde_json::from_str(&data)?,
                    None => vec![json!({"type":"text","text":text.unwrap()})],
                };
                Action::CreateSessionSubmission(CreateSessionSubmissionInput {
                    session_id: session,
                    request_key: key(request_key),
                    content: blocks,
                })
            }
            Command::Submission(Submission::Get { submission }) => {
                Action::GetSessionSubmission(SessionSubmissionRef {
                    submission_id: submission,
                })
            }
            Command::Interaction(Interaction::List { project }) => {
                Action::ListInteractions(ProjectRef {
                    project_id: project,
                })
            }
            Command::Interaction(Interaction::Answer {
                interaction,
                option,
                data,
            }) => Action::AnswerInteraction(AnswerInteractionInput {
                interaction_id: interaction,
                option,
                data: data.map(|v| serde_json::from_str(&v)).transpose()?,
            }),
        };
        render(&remote.execute(action).await?, json);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::work::CreateWorkArgs;
    use super::*;
    use agentmux_core::WorkspaceMode;

    fn create_work_args(args: &[&str]) -> CreateWorkArgs {
        let line = [
            "agentmux",
            "work",
            "create",
            "--project",
            "demo",
            "--agent",
            "reviewer",
        ];
        let options = Options::try_parse_from(line.iter().chain(args)).unwrap();
        match options.command {
            Command::Work(WorkCommands::Create(run)) => run,
            _ => unreachable!(),
        }
    }

    #[test]
    fn run_resolves_the_working_directory_where_the_daemon_can_see_it() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        let text = ["--cwd", ".", "--text", "Review my changes"];
        // The local daemon shares this filesystem, so `.` becomes this directory's real path.
        let local = create_work_args(&text).input(true).unwrap();
        assert_eq!(
            (
                local.project_id.as_str(),
                local.agent_id.as_deref().unwrap()
            ),
            ("demo", "reviewer")
        );
        let workspace = local.workspace.unwrap();
        assert_eq!(workspace.mode, WorkspaceMode::Existing);
        assert_eq!(workspace.path.as_deref(), here.to_str());
        assert_eq!(
            local.content,
            Some(vec![json!({"type":"text","text":"Review my changes"})])
        );
        assert!(!local.request_key.is_empty());
        // A remote daemon cannot see this directory, so only its own absolute paths are sent.
        assert!(create_work_args(&text).input(false).is_err());
        let remote = create_work_args(&["--cwd", "/srv/demo/checkout", "--request-key", "k"])
            .input(false)
            .unwrap();
        assert_eq!(
            remote.workspace.unwrap().path.as_deref(),
            Some("/srv/demo/checkout")
        );
        assert_eq!((remote.request_key.as_str(), remote.content), ("k", None));
        assert!(
            create_work_args(&["--cwd", "missing-directory"])
                .input(true)
                .is_err()
        );

        let managed =
            create_work_args(&["--managed", "--content", r#"[{"type":"text","text":"go"}]"#])
                .input(false)
                .unwrap();
        let workspace = managed.workspace.unwrap();
        assert_eq!(
            (workspace.mode, workspace.path),
            (WorkspaceMode::Managed, None)
        );
        assert_eq!(managed.content.unwrap()[0]["text"], "go");
        // Without a selection the daemon applies the project default.
        assert!(
            create_work_args(&[])
                .input(false)
                .unwrap()
                .workspace
                .is_none()
        );
        let line = [
            "agentmux",
            "work",
            "create",
            "--project",
            "demo",
            "--agent",
            "reviewer",
        ];
        for conflict in [
            &["--managed", "--cwd", "."][..],
            &["--text", "a", "--content", "[]"][..],
        ] {
            assert!(Options::try_parse_from(line.iter().chain(conflict)).is_err());
        }
    }

    #[test]
    fn work_commands_address_a_work_by_its_own_identity() {
        for (verb, close) in [("get", false), ("close", true)] {
            let options = Options::try_parse_from(["agentmux", "work", verb, "w-1"]).unwrap();
            match options.command {
                Command::Work(WorkCommands::Get { work }) => assert!(!close && work == "w-1"),
                Command::Work(WorkCommands::Close { work }) => assert!(close && work == "w-1"),
                _ => unreachable!(),
            }
        }
    }
}
