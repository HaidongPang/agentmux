# Commands and connections

`agentmux daemon` starts the service on the current machine. People use `agentmux project list`, `agentmux work create`, `agentmux work` and `agentmux session` in a terminal. MCP hosts use `agentmux mcp`. All three entry points ship in the same executable.

## Register an agent

On the daemon host, add the following to `~/.agentmux/daemon.toml`. Set `root` to an existing absolute project path and ensure `claude-agent-acp` is available on that machine.

```toml
[[projects]]
id = "demo"
name = "Demo"
root = "/path/to/project"

[[projects.profiles]]
id = "claude"
executable = "claude-agent-acp"
argv = []

[[projects.agents]]
id = "reviewer"
name = "Reviewer"
profile_id = "claude"
```

Restart the daemon and run these commands. The first lists the agents this caller can open. The second returns the platform session ID and creation operation ID. Use that session ID with `session get` to check the outcome.

```sh
agentmux project list --project demo
agentmux session create --project demo --agent reviewer --request-key review-one
```

Removing a project or agent from the configuration and restarting removes it from the catalog. Existing session history remains readable. Reintroducing the same stable IDs reconnects the existing records.

**The launch profile selects backend authentication.** An agent with an existing login can start directly. To authenticate through ACP, set the advertised `auth_method` in `[[projects.profiles]]`. For Codex ACP API key authentication, use `auth_method = "api-key"` and `secret_refs = { CODEX_API_KEY = "env:MY_CODEX_KEY" }`, or refer to a system keyring entry as `keyring:agentmux/entry-name`. The child inherits essential path, user and locale settings plus the profile's declared public variables and secrets. During login, `interaction list --project demo` lists requests for confirmation.

**Allow the origin of a browser-based MCP host.** Place the following settings in the configuration of the daemon or client serving HTTP MCP. Configure a token for that endpoint and set `allowed_origins` to the host page's exact origin. If you bind to a wildcard address and connect through a custom DNS name, include it in `allowed_hosts`. A stdio host can start `agentmux mcp` directly.

```toml
[mcp]
inbound_credential_ref = "env:AGENTMUX_MCP_TOKEN"
allowed_origins = ["https://host.example"]
allowed_hosts = ["agentmux.example"]
```

## Pair a new device

Suppose A runs the daemon and B is a laptop connecting for the first time. This example uses plain HTTP at `http://daemon.example:8080`. That address serves management REST and `/mcp`. Plain HTTP can be enabled independently.

**Start the daemon on A.** A plain HTTP listener needs no certificate.

```sh
agentmux daemon --listen http://daemon.example:8080
```

In a second terminal on A, use the owner's local socket to issue a credential for B. Keep the device ID for revocation. The token is shown once.

```sh
agentmux --socket ~/.agentmux/agentmux.sock device create --name laptop
```

**Import and verify on B.** Transfer the token privately and enter it at the hidden prompt. Scripts can use `device import --stdin`. The client verifies the selected target and server version before saving the credential in B's keyring.

```sh
agentmux --host http://daemon.example:8080 device import
agentmux --host http://daemon.example:8080 project list
```

**List or revoke on A.** Substitute the device ID from the list for `DEVICE_ID`.

```sh
agentmux --socket ~/.agentmux/agentmux.sock device list
agentmux --socket ~/.agentmux/agentmux.sock device revoke DEVICE_ID
```

HTTP and HTTPS both require authentication. Plain HTTP exposes tokens and session content to anyone who can observe the link. Use it on a trusted network. B binds its credential to the management base URL selected during import.

## Save connection settings

The subcommand selects the configuration. `agentmux daemon` reads `~/.agentmux/daemon.toml`. Management commands and `agentmux mcp` read `~/.agentmux/client.toml`. Explicit flags override the file, and file values override built-in defaults.

**Restart the daemon after updating the executable.** A user can replace it through mise or another installer. At startup the daemon inspects `~/.agentmux/agentmux.db` and migrates its schema if required. If the schema is newer than supported, startup exits with both versions. Client-only machines access sessions through the management API.

To make both the management commands and MCP on B use A, put the imported base URL and credential reference in B's `client.toml`. Use the actual keyring reference printed by the import command in place of the example below.

```toml
[daemon]
host = "http://daemon.example:8080"
credential_ref = "keyring:agentmux/daemon-a-http/device-b"
```

```sh
agentmux project list
agentmux mcp
```

This example uses stdio because it configures only the upstream. For a persistent HTTP MCP endpoint on B, set `mcp.listen` and its own inbound authentication reference. Run `agentmux mcp --stdio` to override that for one invocation. Global flags precede the subcommand, for example `agentmux --config ~/.agentmux/client.toml project list` and `agentmux --config ~/.agentmux/daemon.toml daemon`.

## Choose a daemon and an MCP transport

**`--host URL` or `--socket PATH` selects the daemon.** These mutually exclusive global flags precede the subcommand. Supply a management base URL such as `http://daemon.example:8080` or `https://daemon.example:8443` and credentials bound to that base URL. Both the CLI and MCP read `[daemon]` in `client.toml`. With no target in flags or configuration, they use `~/.agentmux/agentmux.sock`.

**`mcp --listen HOST:PORT` or `mcp --stdio` selects how clients reach this MCP frontend.** Flags override the file. `mcp.listen` exposes tools and App resources over HTTP at `/mcp` on the client machine. With no listener, or with `--stdio`, the host uses stdio. Select the upstream daemon independently.

The examples assume built-in defaults and provisioned credentials. Set `DAEMON=https://daemon.example:8443`. The machine running the client is `bridge.example`.

| Goal | Connect via local Unix socket | Connect to a specified daemon |
| --- | --- | --- |
| List agents from a terminal | `agentmux project list` | `agentmux --host "$DAEMON" project list` |
| Serve MCP over stdio | `agentmux mcp` | `agentmux --host "$DAEMON" mcp` |
| Serve HTTP MCP on the client machine | `agentmux mcp --listen bridge.example:8787` | `agentmux --host "$DAEMON" mcp --listen bridge.example:8787` |

**A host can connect directly to the daemon.** With certificates and authentication configured, start `agentmux daemon --listen https://daemon.example:8443` and point the host to `https://daemon.example:8443/mcp`. Repeating `daemon --listen URL` replaces the entire `server.listen` list. HTTP and HTTPS can run alongside the Unix socket.

For the last row, configure the host with `http://bridge.example:8787/mcp`. If the daemon listens only on its socket, run `agentmux mcp` on that machine to expose MCP remotely. If the processes run on different machines, `--host` must reach the daemon's HTTP(S) listener. Both `/mcp` endpoints can serve the same session.

## Open the REST API reference

Open `http://127.0.0.1:8080/docs` in a browser when the daemon listens there. The page loads the OpenAPI document and Redoc script from the daemon, so it also works on a network without internet access.

The JSON, page and script are available over the Unix socket. Use curl to fetch the JSON or the page markup.

```sh
curl --unix-socket ~/.agentmux/agentmux.sock http://localhost/openapi.json
curl --unix-socket ~/.agentmux/agentmux.sock http://localhost/docs
```

For browser access on the daemon host, start the daemon with `agentmux daemon --listen http://127.0.0.1:8080`.

## Start a session and hand it off

List registered agents and use an ID from the catalog to create a session. The IDs below are illustrative.

```sh
agentmux project list
agentmux session create --project demo --agent reviewer
```

After creation, copy the returned session ID, send input and watch the event stream.

```sh
agentmux submission create ses_a --text 'Review error handling in the current changes'
agentmux session watch ses_a
```

In this example `submission create` returns `submissionId=sub_a`. The watcher prints one committed event at a time.

```text
104  user message    inserted into conversation    msg_a
105  foreground      running
106  approval        read test directory           int_a
```

Keep the watcher open or press Ctrl+C. The daemon continues to own the session in either case. In another terminal, use `session get` to read the request and options, then answer with one of the returned option IDs.

```sh
agentmux session get ses_a
agentmux interaction answer int_a --option allow_once
agentmux session list-events ses_a --after 106
```

`allow_once` is an option supplied by the example agent. Options vary per request. If the chat host has already answered, the CLI shows the disposition. A session created in chat also appears in `agentmux session list --project demo` and can be handled with the same commands.

## Use an existing directory for a Work

In a checkout already in use, start a Work through the local daemon and have the reviewer see the files as they are now.

```sh
agentmux work create --project demo --agent reviewer --cwd . --text 'Review my current changes'
```

Over the local socket the CLI resolves `.` against the directory where it was invoked and sends its real absolute path. The daemon validates that path against the selected Project, records the Work and starts the agent in that directory. The command prints the Work as soon as it is recorded. The IDs below are illustrative.

```text
Work  work_a  active
Workspace  existing  ready  /path/to/project
Member  reviewer  ses_a  opening
Input  registered  sub_a
```

`agentmux work get work_a` reads it again. Once the agent has inserted the text, the input line reads `accepted` and a message ID follows. If the agent's backend cannot take the content, such as an image for an agent without image support, the input line reads `rejected` and the reason follows. The member stays active. The member `ses_a` is an ordinary session. Follow it with `agentmux session watch ses_a`, answer its approvals and send follow-up input with the session commands.

For a daemon on another machine, give the checkout's absolute path on that machine. The CLI refuses a relative `--cwd` there because that daemon cannot see the caller's directory.

```sh
agentmux --host https://daemon.example:8443 run --project demo --agent reviewer --cwd /srv/repos/demo --text 'Review the current changes'
```

Omit `--cwd` to use the Project default, which is the Project root unless the Project selects managed workspaces. Omit `--text` to start the member without a first input, or pass `--content JSON` for ordered ACP content blocks. The daemon refuses a path that is relative, missing, outside the Project after resolving symlinks or inside a managed workspace root. A refused request records nothing and starts no agent.

**Retry safely.** `--request-key KEY` owns the Work and its first input. Repeating the command with the same key and arguments prints the original Work, creates no second one and delivers nothing again. This also holds after a daemon restart. The same key with different arguments is a conflict.

**Close.** `agentmux work close work_a` ends intake for the Work and reports `Cleanup  retained  user_owned`. The checkout, its files and the member session stay as they are. Run `agentmux session close ses_a` when the agent should stop. [Workspace request and modes](api-map.md#work-and-input)

## Configure managed workspaces

Add a `workspace` table to a Project in `daemon.toml` when its Works should be able to run in their own checkouts. The Project root must be the top level of a Git work tree with at least one commit. Git must be installed on the daemon host.

```toml
[[projects]]
id = "demo"
name = "Demo"
root = "/path/to/project"

[projects.workspace]
managed_root = "/path/to/agentmux-workspaces/demo"
default_mode = "existing"
retention_seconds = 0
```

| Key | Meaning |
| --- | --- |
| `managed_root` | An existing directory where the daemon creates one checkout per managed Work. It cannot contain a Project root. Without this key the Project offers `existing` only. |
| `default_mode` | `existing` or `managed` for a Work that selects no workspace. The default is `existing`. `managed` requires `managed_root`. |
| `retention_seconds` | How long a closed managed Work keeps its checkout before cleanup may remove it. The default is `0`. |

Restart the daemon after editing the file. `agentmux --json project list --project demo` then reports `managed` in the Project's `workspace.modes`. Start a Work in its own checkout with `--managed`.

```sh
agentmux work create --project demo --agent reviewer --managed --text 'Run the test suite'
```

The daemon creates the Git worktree `<managed_root>/<workId>` from the Project's current `HEAD` commit on a new branch `agentmux/work-<workId>` and starts the agent there. Uncommitted changes in the Project root stay there, and repository hooks do not run. Two managed Works never share a directory. If Git or the managed root is unavailable, the command fails and no agent starts. A failure while preparing the checkout is reported on the Work, and the daemon tries no other directory.

`agentmux work close WORK` ends intake. The daemon removes the checkout once it has seen the member session's backend exit, the retention has elapsed and the checkout holds no file of its own, ignored files included. `agentmux work get WORK` reports the decision on its `Cleanup` line.

| Cleanup line | Meaning | What to do |
| --- | --- | --- |
| `pending  active` | The member's backend still runs. | Close the session with `agentmux session close SESSION`. The daemon checks again by itself. |
| `pending  retention` | The retention has not elapsed. | Wait. The daemon checks again by itself. |
| `blocked  dirty` | The checkout has modified, staged, untracked or ignored files, or a commit that no branch or tag holds. The evidence lists them. Ignored files appear with `!!`. | Commit, move or delete the files, then run `work close` again. |
| `blocked  unverified` | A backend process started in the checkout and the daemon never saw it exit, for example because the daemon was killed. That process may still run there. | The daemon keeps this checkout for good. Check that no process uses it, then remove it yourself with `git -C PROJECT_ROOT worktree remove PATH`. |
| `blocked  replaced`, `foreign` or `missing` | The directory is not the checkout the daemon provisioned, the Project no longer configures its managed root, or the directory is gone. | Inspect the path by hand. The daemon leaves it alone. |
| `blocked  provider_failed` | Git refused the removal. The evidence carries its message. | Resolve the cause, then run `work close` again. |
| `removed  clean` | Git removed the checkout. | Nothing. A branch that gained commits is kept. |

Cleanup runs `git worktree remove` without force, and only on a checkout with nothing in it but the committed tree. A file matched by `.gitignore`, such as a log or build output, keeps the checkout until you move or delete it. The Work's branch is deleted only while it still points at the commit it started from. [Workspace lifecycle](architecture.md#work-workspace)

## Use a multi-member Work

Save a JSON TreeSpec using configured agent IDs. This example starts a review lead and a second member in the same Work. The children follow their parent when a branch moves.

```json
{
  "nodes": [
    {"key": "lead", "agentId": "reviewer", "name": "Review lead"},
    {"key": "tests", "agentId": "reviewer", "responsibility": "Verify tests"}
  ],
  "roots": ["lead"],
  "adjacency": {"lead": ["tests"], "tests": ["lead"]},
  "resultMemberKey": "lead"
}
```

```sh
agentmux work create --project demo --spec review.json --cwd . --text 'Review my current changes'
agentmux work list --project demo
agentmux tree get WORK
agentmux tree node list WORK
agentmux entry create WORK --to MEMBER --text 'Check the test changes'
agentmux entry list WORK
```

The CLI reads the TreeSpec locally. The daemon checks it and assigns a stable ID to each node. Every member session uses the selected Work directory. The optional first input goes to the roots, as does later input with no `--to` arguments. Use member IDs with repeated `--to` to select specific recipients. The Entry records each submission and its observed acceptance.

Use `agentmux work create --project demo` to create a Work before choosing members. Attach a tree with `agentmux tree create WORK --spec review.json`. Use `agentmux tree node update WORK MEMBER --parent PARENT` to move a branch with its sessions intact. `--if-revision` pins an edit to an observed revision, and `--request-key` reconciles a retry. [Tree routes and mutation rules](agent-tree-api.md)

## Exchange messages and publish a conclusion

```sh
agentmux tree node list WORK
agentmux message create WORK --to MEMBER --text 'Please verify the result'
agentmux message list WORK --to MEMBER
agentmux message get WORK MESSAGE
agentmux work update-result WORK --text 'The result has been verified'
agentmux work get WORK
agentmux work close WORK
```

Use the instance ID from the member directory. A connected Work member can discover peers and send from its own ACP session when the backend accepts stdio MCP servers. The mailbox receipt tracks delivery. For a deliberate revision, `--if-revision REV` pins a result write to the snapshot you reviewed. Use the same `--request-key KEY` and text after an interrupted request. Publishing can happen multiple times while the Work remains open. `work close` ends intake and keeps the result. [Bindings and authorization](api-map.md#messages-and-tasks)

## Configure event subscriptions

Add a subscription to `daemon.toml` on the daemon's machine. The TreeSpec path is relative to that file. This example matches normalized PR updates and groups them by subject.

```toml
[[subscriptions]]
id = "pr-review"
project = "demo"
source = "ci"
type = "pull_request.updated"
tree_spec = "review.json"
correlation_key = "pr-review:{subject}"
```

Restart the daemon to apply the subscription. Save a normalized event as `event.json`.

```json
{
  "source": "ci",
  "id": "delivery-42-1",
  "type": "pull_request.updated",
  "subject": "org/repo#42",
  "data": {"commit": "abc123", "title": "Add tests"}
}
```

```sh
agentmux --json event create --project demo --file event.json
agentmux event get --project demo EVENT
agentmux event list --project demo
```

Use a unique source event ID for each delivery. An identical replay returns the same AgentMux event ID. A new event with the same subject and correlation key appends an Entry to the active Work. The daemon rereads the TreeSpec when it needs to start a new Work. Matching subscriptions report `pending`, `admitted`, or `failed`. Mismatched and disabled subscriptions report `skipped`. Inspect an admitted event to see the Work, Entry, and delivery status for each member. Send the same envelope to `POST /api/projects/{projectId}/events` or use `agentmux_create_project_event` with `projectId` and `event`. A source adapter supplies the authenticated normalized event. [Event API map](api-map.md#project-events-and-subscriptions)

## Command reference

The [REST, CLI and MCP operation map](api-map.md) lists session, Work, tree, messaging, event and administration operations and identifies their implementation status.

| Goal | Command | Result |
| --- | --- | --- |
| Start the service | `agentmux daemon [--listen URL]` | Opens the Unix socket by default. Every configured HTTP(S) listener serves management REST and `/mcp`. |
| Pair and revoke devices | `device create --name NAME`, `device import [--stdin]`, `device list`, `device revoke ID` | The owner issues, lists and revokes on the daemon host. The new device verifies the target and saves its own credential. |
| Find projects, agents and profiles | `agentmux project list [--project PROJECT]` | Stable IDs, permissions, capabilities and reasons for unavailable actions. |
| Start a Work | `agentmux work create --project PROJECT --agent AGENT [--cwd DIR \| --managed] [--text TEXT]` | Records a Work, starts its one member in the selected workspace and submits the first input. Accepts `--request-key KEY` and `--content JSON`. |
| Inspect or close a Work | `agentmux work get WORK` or `agentmux work close WORK` | Show reads the workspace binding, the member session, the first input and the latest conclusion. Close ends intake, keeps an existing directory and reclaims a clean managed checkout. |
| Open or list sessions | `agentmux session create --project PROJECT --agent AGENT` or `agentmux session list --project PROJECT` | A new session ID or existing sessions in the project. Creation accepts `--request-key KEY`. |
| Inspect or resume | `agentmux session get SESSION` or `agentmux session resume SESSION` | Show reads the daemon snapshot. Resume contacts the backend and reports whether context was restored and synchronized. |
| Send input or check delivery | `agentmux submission create SESSION --text TEXT` or `agentmux submission get SUBMISSION` | Submission ID, acceptance and message ID when known. Send another input in the same session to follow up. |
| Read or follow events | `agentmux session list-events SESSION [--after SEQ]` or `agentmux session watch SESSION` | One page and its next cursor, or a continuous ordered stream. |
| Answer a request | `agentmux interaction answer INTERACTION --option OPTION` | Answers a permission request. Use `--data JSON` for a structured elicitation matching its schema. |
| Cancel or close | `agentmux session cancel SESSION` or `agentmux session close SESSION` | Writing cancellation records that it was sent. A matching cancelled foreground update confirms the stop. Backend closure is confirmed separately. |

The `agentmux tree` commands create, inspect and edit the live tree of a Work. For example, `agentmux tree node update w42 ai_api --parent ai_test` moves the whole API review branch under the test reviewer. [Tree command and MCP mapping](agent-tree-api.md#resources-and-operations)

`agentmux work update-result` publishes the conclusion and subsequent revisions. The [Work result and closure contract](architecture.md#work-results-and-closure) maps each command to REST and MCP and defines its observable state.

## Terminal behavior

**Output.** Human-readable output is the default. Set `cli.output` for a different default. Lists include session and agent IDs, foreground state, pending approvals and last observation. Details add connection state, background activities and available actions. `--json` prints one JSON object for ordinary queries. `watch --json` prints one typed record per line, including replacement snapshots and their cursors. In stdio MCP mode, stdout carries only protocol messages and stderr carries diagnostics. [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports#stdio)

**Snapshots and watching.** `session get` returns a consistent snapshot, view generation and cursor. `session watch` shows a summary then follows events after its cursor. Use `session list-events SESSION_ID --after CURSOR` to request a page from a known cursor. On `view_replaced`, `watch` fetches the entire snapshot and resumes from its new cursor. A script paging with `session list-events` must likewise call `session get` on replacement or cursor expiry.

**Stop watching or cancel work.** Ctrl+C stops the local watcher. To stop foreground work, run `session cancel`. Before cancel or close, the CLI reads the current connection generation and control version and supplies both as preconditions. A conflict tells the user to inspect the new state before deciding.

**Uncertain delivery.** The `work create`, `session create` and `submission create` commands assign a request key before first dispatch. In terminal mode the CLI first prints it to stderr. Reconcile a lost connection with the same key and parameters. Scripts can pass `--request-key KEY`. Successful registration can return `submissionId` and exit while the model is running. Invalid arguments, an unreachable service, permission failures and conflicts produce nonzero status and identify the failing step.

**Server identity.** Management commands and `agentmux mcp` check `AgentMux-Server-Version` before interpreting each management response. A mismatch reports the target, actual version and supported versions. Writes carry the negotiated version so the daemon can reject stale requests before executing. [Connection negotiation](session-contract.md#management-connections-and-version-negotiation)

**Connection failures.** If `--host` is unreachable, the CLI or MCP tool reports the selected daemon. Reconcile a submission against that same target. If the local `--listen` port is in use, `agentmux mcp` reports the bind failure and exits.

See the [session contract](session-contract.md) for operations, errors and recovery shared across all entry points.
