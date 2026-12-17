# AgentMux

AgentMux gives terminal users and MCP hosts access to the same long-lived sessions with ACP agents. Each platform ships one executable, `agentmux`. Run the daemon on the machine where agents should work, then connect from that machine or another device.

| Entry point | What it does |
| --- | --- |
| `agentmux daemon` | Runs agents and owns sessions, approvals and events. It listens on a local Unix socket and can also listen on HTTP and HTTPS. Each network listener serves MCP tools and App resources at `/mcp`. |
| `agentmux project list`, `agentmux work create`, `agentmux work …`, `agentmux session …` | Lets a terminal user start Works and manage sessions over the local socket or a specified daemon address. |
| `agentmux mcp` | Serves MCP over stdio or HTTP. It uses the same daemon connection settings as the management commands. |

Install or update the executable with a tool such as mise. On its next start, the daemon reads the schema version of `~/.agentmux/agentmux.db` and completes any required migration before serving requests.

For example, a caller can start two independent reviews in chat. After closing the chat, the user can find both sessions in the terminal and answer an approval in one of them. The caller chooses the agents, assigns work and combines the results.

To have an agent look at a checkout as it is now, run `agentmux work create --project demo --agent reviewer --cwd . --text "Review my changes"` inside it. The daemon records a Work, starts the reviewer in that directory and delivers the text through the reviewer's session. A Project can also grant managed Git checkouts to Works that need a directory of their own.

Run a multi-member Work with `agentmux work create --project demo --spec review.json` and inspect it with `agentmux tree get WORK`. A normalized event can also open or continue a Work according to subscriptions in `daemon.toml`. [Trees and event setup](docs/cli.md#use-a-multi-member-work)

## Run from source

Build from the project root on macOS or Linux with Rust 1.90 or later, Node.js 24 and Python 3. Prepare the web assets before building the executable. See [CLI and configuration](docs/cli.md) for configuration and database paths.

```sh
python3 tooling/prepare-assets.py
cargo build --locked --release
./target/release/agentmux daemon
```

In a second terminal, run `./target/release/agentmux project list`. A new installation has an empty catalog. Configure projects, launch profiles and agents in `~/.agentmux/daemon.toml`, then restart the daemon. Managed Work workspaces need Git on the daemon host.

| Read | What it covers |
| --- | --- |
| [Architecture and layered class diagram](docs/architecture.md) | The three layers, management REST and SDK, MCP entry points, and session ownership. |
| [REST, CLI and MCP operation map](docs/api-map.md) | Resource operations, matching commands and tools, and the status of each mapping. |
| [CLI and connection examples](docs/cli.md) | Select a daemon, expose MCP over stdio or HTTP, start Works in an existing or managed workspace, and control sessions from a terminal. |
| [Session contract](docs/session-contract.md) | Handoff between clients, input acceptance and recovery after a disconnect. |
| Management OpenAPI | The REST contract served at `/openapi.json` and used to generate the Rust SDK. The daemon renders it with Redoc at `/docs`. [Access the reference](docs/cli.md#open-the-rest-api-reference) |
| [Delivery and acceptance](docs/delivery.md) | Single-binary distribution, schema migrations, cross-machine operation and recorded test results. |
| [Project guidelines](AGENTS.md) | Development conventions and verification. |
| [Contributing](CONTRIBUTING.md) | Branches, commits, issues, pull requests, CI checks and release promotion. |

## Releases

The [release workflow](.github/workflows/release.yml) builds and tests AgentMux for macOS and Linux on ARM64 and x86-64. Tag a commit on `master` with a version such as `v0.1.0` that matches the workspace version in `Cargo.toml`. Push the tag to publish one executable per target and `SHA256SUMS`. Run the workflow manually to verify the same builds before tagging.

Download the executable for your platform and mark it executable before running it. For example, on Apple silicon, run `chmod +x agentmux-v0.1.0-aarch64-apple-darwin` after downloading it.
