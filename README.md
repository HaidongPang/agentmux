# ![AgentMux](docs/diagrams/agentmux-banner.svg)

<p align="center">
  <strong><a href="#architecture">Architecture</a></strong> ·
  <a href="#quickstart">Quickstart</a> ·
  <a href="docs/api-map.md">API</a> ·
  <a href="docs/cli.md#configure-event-subscriptions">Events</a>
</p>

**AgentMux is a message-driven runtime for people and coding agents.** Each **Work** brings a team, a workspace, and a result together under one ID. Clients manage resources through **REST**. The design puts scheduling and delivery behind a single **message bus** inside the daemon.

One Rust binary includes the daemon, CLI, and Model Context Protocol (MCP) server. Agents connect through the Agent Client Protocol (ACP v1 or v2).

> [!NOTE]
> The diagram shows the target architecture. [Version 0.1.0](docs/delivery.md#verified-implementation) supports agent teams, direct messages, project events, and persistent sessions. The unified bus and human members in the tree are planned.

## Architecture

### How a team shares work

Imagine that PR #42 limits users to three login attempts. One agent reviews the code. Another checks whether a fourth attempt can slip through.

| Resource | Role in the review |
| :--- | :--- |
| **Project** | Defines the repository, available agents, and workspace policy. |
| **Work** | Keeps the review under one ID across commits. Use an existing checkout or a [managed Git worktree](docs/cli.md#configure-managed-workspaces). |
| **Member tree** | Records each reviewer's role and member ID. Today, people act as operators. The design lets people join the tree, exchange messages, and handle approvals alongside agents. |
| **Session** | Each agent has its own conversation. Both reviewers can use the same configuration and see the same files. |
| **Result** | The owner or designated reviewer publishes a conclusion. Each new **Entry** starts another round and keeps the previous conclusion visible. |

### How a message reaches one member

The reviewer wants a second opinion. A [direct message](docs/api-map.md#messages-and-tasks) addresses the test agent by its instance ID. The daemon identifies the sender from the authenticated request.

```http
POST /api/works/{workId}/messages
Content-Type: application/json
AgentMux-Expected-Server-Version: 0.1.0

{
  "recipientId": "{agentInstanceId}",
  "text": "Can you reproduce a fourth login attempt?",
  "requestKey": "pr42-check-login-limit"
}
```

Only the test agent receives the question. The review stays on the same Entry. A `201 Created` response confirms that the message exists. Read the URL in `Location` to check delivery.

### What the message bus adds

The proposed bus persists every internal message and supports two ways to coordinate work.

- **Synchronous requests** wait for a reply, an error, or a timeout. For example, the Work controller registers a review and returns its ID.
- **Asynchronous sends** wait for storage confirmation. A worker can then deliver the question to an agent session or a human inbox. The caller can check progress separately.

Today, a [project subscription](docs/cli.md#configure-event-subscriptions) can turn `pull_request.updated` into a new Work or another round of an open review. The planned journal brings external events, Work changes, and session updates into one ordered stream. Readers keep independent cursors. Workers can share a subscription and retry unacknowledged deliveries.

<details>
<summary><strong>How replay will work</strong></summary>

The daemon will batch writes to SQLite while preserving each ACP update in order. It will assemble live replies in memory and rebuild past replies on demand, avoiding a new copy of the full reply after every chunk. Closing a Work or Session keeps its history. Explicit deletion would remove the messages it owns.

</details>

## Quickstart

### 1. Build from source

On Linux or macOS, run these commands from the repository root with Rust 1.90+, Node.js 24, npm, and Python 3. The review example uses `jq` to capture IDs.

```sh
python3 tooling/prepare-assets.py
cargo build --locked --release
```

### 2. Register a reviewer

Create `~/.agentmux/` if needed. Add the project below to `~/.agentmux/daemon.toml` and set `root` to the absolute path of your checkout. Install `claude-agent-acp` on the daemon's `PATH` and authenticate it, or [use another ACP agent](docs/cli.md#register-an-agent).

```toml
[[projects]]
id = "demo"
name = "Demo"
root = "/absolute/path/to/checkout"

[[projects.profiles]]
id = "claude"
executable = "claude-agent-acp"
argv = []

[[projects.agents]]
id = "reviewer"
name = "Reviewer"
profile_id = "claude"
```

Start the daemon in the first terminal. By default it listens on the local Unix socket at `~/.agentmux/agentmux.sock`.

```sh
./target/release/agentmux daemon
```

### 3. Run the review

Open a second terminal at the AgentMux repository root. Start two instances of `reviewer`, send a question to `Tests`, and follow its session.

```sh
export PATH="$PWD/target/release:$PATH"
agentmux project list --project demo

WORK=$(agentmux --json work create --project demo --agent reviewer \
  --text 'Review the login retry limit in this checkout.' | jq -r .workId)

TESTS=$(agentmux --json tree node create "$WORK" --agent reviewer \
  --name Tests | jq -r .node.agentInstanceId)

SESSION=$(agentmux --json message create "$WORK" --to "$TESTS" \
  --text 'Check whether a fourth login attempt is blocked.' \
  | jq -r .delivery.sessionId)

agentmux tree get "$WORK"
agentmux session watch "$SESSION"
```

The tree shows both member IDs. Press **Ctrl+C** to stop watching while the agents continue. You can also [start the whole team from a JSON file](docs/cli.md#use-a-multi-member-work).

<details>
<summary><strong>Read the same Work through REST or MCP</strong></summary>

From the same terminal, read the review and follow the test agent's session over the local socket.

```sh
socket="$HOME/.agentmux/agentmux.sock"
base=http://localhost/api
curl --unix-socket "$socket" "$base/works/$WORK"
curl -N --unix-socket "$socket" -H 'Accept: text/event-stream' \
  "$base/v1/sessions/$SESSION/events"
```

Configure an MCP host to launch `agentmux mcp --stdio` or [pair a device over HTTPS](docs/cli.md#pair-a-new-device). The daemon also serves `/mcp` on configured network listeners. [Connection options and authentication](docs/cli.md#choose-a-daemon-and-an-mcp-transport)

</details>

## Documentation

| Goal | Guides |
| :--- | :--- |
| Operate a team | [CLI and MCP](docs/cli.md) · [Agent trees](docs/agent-tree-api.md) · [Approvals and recovery](docs/session-contract.md) |
| Build an integration | [REST, CLI, and MCP map](docs/api-map.md) · [OpenAPI and Redoc](docs/cli.md#open-the-rest-api-reference) · [Rust SDK](crates/sdk/) · [Project events](docs/api-map.md#project-events-and-subscriptions) |
| Explore the implementation | [Current architecture](docs/architecture.md) · [Verification](docs/delivery.md) · [Project guidelines](AGENTS.md) · [Contributing](CONTRIBUTING.md) |

[Release builds](.github/workflows/release.yml) include one binary per target for macOS and Linux on ARM64 and x86-64, plus `SHA256SUMS`.
