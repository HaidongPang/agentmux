# REST, CLI and MCP operation map

A Work groups one objective and its Agent tree. An Entry gives the Work a new round of input. A Message addresses a member by instance ID. A Session exposes the backend conversation and its controls. For a PR review, a caller can create a Work and its tree together, add the review request, read the conclusion and close the Work.

## Operation names

Use a verb and a resource for each OpenAPI operation ID. The Rust SDK uses the same name in snake case and generates an operation-specific request and response. MCP adds the `agentmux_` prefix to its tool names.

| OpenAPI operation | HTTP | SDK request | SDK response |
| --- | --- | --- | --- |
| `ListWorks` | `GET /api/projects/{projectId}/works` | `ListWorksRequest` | `ListWorksResponse` |
| `GetWork` | `GET /api/works/{workId}` | `GetWorkRequest` | `GetWorkResponse` |
| `CreateWork` | `POST /api/works` | `CreateWorkRequest` | `CreateWorkResponse` |
| `UpdateTreeNode` | `PATCH /api/works/{workId}/tree/nodes/{agentInstanceId}` | `UpdateTreeNodeRequest` | `UpdateTreeNodeResponse` |

SDK requests collect path and query parameters and carry a `body` field when the operation has a JSON body. The OpenAPI schema for that JSON has the same operation name with a `Body` suffix. GET sends its parameters in the URL. A successful `204` has an empty response body. Reused schemas such as `TreeSpec` and `WorkspaceMode` have one shared name.

A Work ID is assigned by the daemon, so creation uses POST. PUT targets the known tree URI. The REST operation is `PutTree`, while MCP and the CLI expose creation and replacement separately to express the required precondition. Workflow commands such as `CloseWork`, `CancelSession` and `ResumeSession` use POST on the relevant resource.

## Resource tree

The Redoc sidebar at `/docs` shows operations under their target resource. The resource tags sit under Work collaboration, Projects and events, Agent sessions and Daemon administration. For example, `ListWorks` appears under Works because it returns Works scoped to the project in its path.

Start a Work at `/api/works` and name its project in the request. Use the returned Work ID to inspect its state, edit its tree, deliver input or close it. The following paths are registered in the daemon.

```text
/api
├── projects                               List projects and configured agents
│   └── {projectId}
│       ├── works                          List Works
│       └── events                         Create or list project events
│           └── {eventId}                  Get a project event
├── works                                  Create a Work
│   └── {workId}                           Get the Work or update its result
│       ├── close                          Close the Work
│       ├── tree                           Get, put or delete the tree
│       │   └── nodes                      List or create nodes
│       │       └── {agentInstanceId}      Get, update or delete a node
│       │           └── subtree            Get or delete a branch
│       ├── entries                        Create or list Entries
│       │   └── {entryId}                  Get an Entry
│       └── messages                       Create or list messages
│           └── {messageId}                Get a message
└── v1
    ├── server-info                        Get the daemon version and capabilities
    ├── devices                            List devices or create a credential
    │   └── {deviceId}/revoke               Revoke a credential
    ├── interactions                       List agent interactions
    │   └── {interactionId}/answer          Answer an interaction
    ├── member/context                     Get the authenticated Work membership
    ├── sessions                           List or create sessions
    │   └── {sessionId}                    Get a session
    │       ├── resume, cancel, close      Control the session
    │       ├── submissions                Create an input submission
    │       └── events                     List or follow session events
    └── submissions/{submissionId}         Get an input submission
```

For example, `GET /api/works/w42/tree/nodes`, `agentmux tree node list w42` and the MCP tool `agentmux_list_tree_nodes` all return the member directory for the same Work. The daemon's network MCP endpoint is at `/mcp`.

| Status | What the row establishes |
| --- | --- |
| Code | The operation is registered in the current Rust source. The HTTP method and resource match the exported contract. |
| Design | The REST, CLI and MCP mapping is specified in the tree or Work contract. Implementation is pending. |
| Bindings | The REST method and path are specified. The CLI spelling and MCP tool in the row are proposed. |
| Proposal | The resource or workflow has been discussed. The row proposes its public operation, or an explicitly marked extension to a current operation. |

**Reading the paths.** `P` means `/api/projects/{projectId}`, `W` means `/api/works/{workId}`, `T` means `W/tree`, `N` means `T/nodes/{agentInstanceId}`, and `S` means `/api/v1/sessions/{sessionId}`. Prepend `agentmux` to each CLI command and replace capitalized arguments with actual IDs, text or filenames. Tool names are written in full. A dash marks a surface with no separate public operation.

## Work and input

| Intent | REST | CLI | MCP tool | Status |
| --- | --- | --- | --- | --- |
| List Works in a project | `GET P/works` | `work list --project P` | `agentmux_list_works` | Code |
| Create a Work with optional members and first input | `POST /api/works` | `work create --project P [--agent AGENT \| --spec FILE] [--cwd DIR \| --managed] [--text TEXT]` | `agentmux_create_work` | Code |
| Read state, workspace, member session and first input | `GET W` | `work get W` | `agentmux_get_work` | Code |
| Read the latest conclusion in that snapshot | `GET W`, read `result` | `work get W` | `agentmux_get_work` | Code |
| Publish or revise the conclusion | `PATCH W` with `If-Match` and `Idempotency-Key` | `work update-result W --text TEXT [--if-revision REV]` | `agentmux_update_work_result` | Code |
| Close the Work | `POST W/close` | `work close W` | `agentmux_close_work` | Code |
| Append a round of input | `POST W/entries` | `entry create W --text TEXT` | `agentmux_create_work_entry` | Code |
| List rounds of input | `GET W/entries` | `entry list W` | `agentmux_list_work_entries` | Code |
| Read an input, its origin and per-recipient delivery | `GET W/entries/{entryId}` | `entry get W ENTRY` | `agentmux_get_work_entry` | Code |
| Trace decisions, assignments, deliveries and results | `GET W/timeline` | `work timeline W [--after CURSOR]` | `agentmux_get_work_timeline` | Proposal |

Send `projectId`, `requestKey` and optional `workspace` when starting a Work. Supply either `agentId` or an inline `tree` to attach members. The CLI expands a local TreeSpec for `--spec FILE`. A Work started without members can acquire its tree later. An optional `content` starts the first Entry. An Entry without an explicit recipient list goes to the current roots. Later input can explicitly select member IDs through `recipients` or repeated `--to MEMBER`. The Work snapshot links to its tree and records `initialEntryId` when applicable. The one-agent shortcut also exposes its session and first submission directly.

**Workspace selection.** Work creation through REST and MCP accepts a `workspace` object. To reuse files already on the daemon host, include this field in the request.

```json
{
  "projectId": "demo",
  "agentId": "reviewer",
  "requestKey": "review-42",
  "workspace": {
    "mode": "existing",
    "path": "/srv/repos/demo"
  },
  "content": [{ "type": "text", "text": "Review my changes" }]
}
```

Pass `{"workspace":{"mode":"managed"}}` to select the Project's managed workspace provider. A managed workspace takes no `path`. An omitted `workspace` uses the Project default. The CLI's `--cwd DIR` selects `existing` and `--managed` selects `managed`. A call using the local Unix socket can supply a path relative to the invocation directory. Over HTTP(S), the CLI expects a daemon-host absolute path and forwards it for server-side validation. REST and MCP always take a daemon-host absolute path. `ListProjects` returns each Project's `workspace.defaultMode` and the `workspace.modes` it offers. [Workspace lifecycle](architecture.md#work-workspace)

## Agent tree

| Intent | REST | CLI | MCP tool | Status |
| --- | --- | --- | --- | --- |
| Inspect the entire tree | `GET T` | `tree get W` | `agentmux_get_tree` | Code |
| Create a tree for this Work | `PUT T` with `If-None-Match: *` | `tree create W --spec FILE` | `agentmux_create_tree` | Code |
| Replace the whole topology | `PUT T` with `If-Match` | `tree replace W --spec FILE` | `agentmux_replace_tree` | Code |
| Remove the live tree | `DELETE T` | `tree delete W` | `agentmux_delete_tree` | Code |
| Discover member IDs and responsibilities | `GET T/nodes` | `tree node list W` | `agentmux_list_tree_nodes` | Code |
| Add a top-level member or a child | `POST T/nodes` | `tree node create W --agent AGENT [--parent ID]` | `agentmux_create_tree_node` | Code |
| Inspect a member | `GET N` | `tree node get W ID` | `agentmux_get_tree_node` | Code |
| Edit metadata or move a branch | `PATCH N` | `tree node update W ID` | `agentmux_update_tree_node` | Code |
| Remove a leaf | `DELETE N` | `tree node delete W ID` | `agentmux_delete_tree_node` | Code |
| Inspect a member and its descendants | `GET N/subtree` | `tree subtree get W ID` | `agentmux_get_subtree` | Code |
| Remove a member and its descendants | `DELETE N/subtree` | `tree subtree delete W ID` | `agentmux_delete_subtree` | Code |

A TreeSpec file and an inline adjacency list or matrix feed the same constructor. The CLI expands its local file before calling REST. The tree stores effective membership and topology. To reparent a branch, pass `--parent NEW_ID` or set `parentId` on the node. Identities and conversations follow the branch. An authenticated caller addresses a current member by its instance ID. The parent links describe organization. [API, examples and concurrency](agent-tree-api.md)

## Messages and tasks

| Intent | REST | CLI | MCP tool | Status |
| --- | --- | --- | --- | --- |
| Send a direct message to a member | `POST W/messages` | `message create W --to MEMBER --text TEXT` | `agentmux_create_work_message` | Code |
| Read an inbox, optionally after a cursor | `GET W/messages?recipientId=MEMBER` | `message list W --to MEMBER [--after CURSOR]` | `agentmux_list_work_messages` | Code |
| Read a message and its delivery evidence | `GET W/messages/{messageId}` | `message get W MESSAGE` | `agentmux_get_work_message` | Code |
| Register an assignable task | `POST W/tasks` | `task create W --title TITLE` | `agentmux_create_task` | Proposal |
| List tasks or filter by assignee | `GET W/tasks` (optional `assigneeId`) | `task list W [--assignee MEMBER]` | `agentmux_list_tasks` | Proposal |
| Inspect a task | `GET W/tasks/{taskId}` | `task get W TASK` | `agentmux_get_task` | Proposal |
| Assign work, record progress or record an outcome | `PATCH W/tasks/{taskId}` | `task update W TASK` | `agentmux_update_task` | Proposal |

A message body supplies `recipientId`, `text` and `requestKey`. The response has status 201 and a `Location` for the message. The daemon supplies the sender from the authenticated identity. The owner can page through all messages or filter by recipient. Members can page through their own inbox and inspect messages they sent or received. Agent sessions get their identity and Work from `agentmux_get_work_member_context` over the injected stdio relay. The message receipt links to its underlying Entry and shows current delivery evidence. [Member tool scope and lifecycle](architecture.md#member-discovery-and-messaging)

## Project events and subscriptions

| Intent | REST | CLI | MCP tool | Status |
| --- | --- | --- | --- | --- |
| Submit a normalized event | `POST P/events` | `event create --project P --file FILE` | `agentmux_create_project_event` | Code |
| List received events | `GET P/events` | `event list --project P` | `agentmux_list_project_events` | Code |
| Trace subscriptions and resulting Works and Entries | `GET P/events/{eventId}` | `event get --project P EVENT` | `agentmux_get_project_event` | Code |
| List event sources | `GET P/event-sources` | `event-source list --project P` | `agentmux_list_event_sources` | Proposal |
| Register a source | `POST P/event-sources` | `event-source create --project P --file FILE` | `agentmux_create_event_source` | Proposal |
| Read a source's settings | `GET P/event-sources/{sourceId}` | `event-source get --project P SOURCE` | `agentmux_get_event_source` | Proposal |
| Update a source | `PATCH P/event-sources/{sourceId}` | `event-source update --project P SOURCE --file FILE` | `agentmux_update_event_source` | Proposal |
| Remove a source definition | `DELETE P/event-sources/{sourceId}` | `event-source delete --project P SOURCE` | `agentmux_delete_event_source` | Proposal |
| List subscriptions | `GET P/subscriptions` | `subscription list --project P` | `agentmux_list_subscriptions` | Proposal |
| Create a subscription | `POST P/subscriptions` | `subscription create --project P --file FILE` | `agentmux_create_subscription` | Proposal |
| Inspect its matching and Work selection rules | `GET P/subscriptions/{subscriptionId}` | `subscription get --project P SUB` | `agentmux_get_subscription` | Proposal |
| Change its rules or enabled state | `PATCH P/subscriptions/{subscriptionId}` | `subscription update --project P SUB --file FILE` | `agentmux_update_subscription` | Proposal |
| Remove the subscription | `DELETE P/subscriptions/{subscriptionId}` | `subscription delete --project P SUB` | `agentmux_delete_subscription` | Proposal |

Source adapters verify their native events and submit normalized events through the same project operation. The daemon records the event and evaluates configured subscriptions. Each disposition identifies the selected Work and Entry when available, with the deliveries shown in its trace. Events with the same source identity and content reuse the original event record.

The implemented subscriptions are read from `daemon.toml`. They select events by source and type, correlate by subject and load a TreeSpec when a new Work is needed. See [configure event subscriptions](cli.md#configure-event-subscriptions) for the event envelope and complete example. Source administration and subscription administration routes remain proposed.

## Projects and backend sessions

| Intent | REST | CLI | MCP tool | Status |
| --- | --- | --- | --- | --- |
| Discover projects, configured agents and launch profiles | `GET /api/projects` | `project list [--project P]` | `agentmux_list_projects` | Code |
| Create a session | `POST /api/v1/sessions` | `session create --project P --agent AGENT` | `agentmux_create_session` | Code |
| List sessions | `GET /api/v1/sessions` | `session list [--project P]` | `agentmux_list_sessions` | Code |
| Find sessions behind a Work member | `GET /api/v1/sessions?workId=W&agentInstanceId=MEMBER` | `session list --work W --member MEMBER` | `agentmux_list_sessions` with both filters | Proposal |
| Inspect a session snapshot | `GET S` | `session get S` | `agentmux_get_session` | Code |
| Reconnect and synchronize | `POST S/resume` | `session resume S [--full-history]` | `agentmux_resume_session` | Code |
| Send input directly to a backend session | `POST S/submissions` | `submission create S --text TEXT` | `agentmux_create_session_submission` | Code |
| Inspect the input receipt | `GET /api/v1/submissions/{submissionId}` | `submission get ID` | `agentmux_get_session_submission` | Code |
| Page through backend activity | `GET S/events` as JSON | `session list-events S [--after CURSOR]` | `agentmux_list_session_events` | Code |
| Follow backend activity live | `GET S/events` as SSE | `session watch S` | `agentmux_list_session_events` by cursor | Code |
| Request foreground cancellation | `POST S/cancel` | `session cancel S` | `agentmux_cancel_session` | Code |
| Close the backend session | `POST S/close` | `session close S` | `agentmux_close_session` | Code |
| List pending approvals and questions | `GET /api/v1/interactions?projectId=P` | `interaction list --project P` | `agentmux_list_interactions` | Code |
| Answer an approval or structured question | `POST /api/v1/interactions/{interactionId}/answer` | `interaction answer ID --option OPTION` or `--data JSON` | `agentmux_answer_interaction` | Code |

`ListProjects` and `ListSessions` accept the optional `projectId` query parameter. The existing event page reads from a cursor, and the CLI watcher opens a snapshot before following SSE. MCP reads a page, then uses its returned cursor. A project Event such as a PR update enters through `P/events`. Backend observations such as assistant output and permission requests are read at `S/events`. The MCP registry includes projects, sessions, Work lifecycle, trees, Entries and normalized events. [Operation registry](../crates/core/src/api.rs) · [CLI definitions](../crates/client/src/cli/mod.rs) · [MCP registration](../crates/client/src/mcp/server.rs)

### Choosing the agent and its session settings

In `~/.agentmux/daemon.toml`, an entry such as `reviewer` in `[[projects.agents]]` selects a launch profile through `profile_id`. The profile provides the backend executable, arguments, environment and credential references. A directly opened session starts in the project directory. A Work member starts in the Work workspace and receives the scoped member tools when its backend supports stdio MCP. The project agent's `role` describes it in the project list. [Configuration example](cli.md#register-an-agent) · [Configuration types](../crates/core/src/lib.rs) · [Session creation](../crates/server/src/session/mod.rs)

**ACP v2 Preview.** The backend is already connected when the daemon calls `session/new`. The only required request field is an absolute `cwd`. The optional fields are `additionalDirectories`, `mcpServers`, `systemPrompt` and the extension metadata `_meta`. Extra roots, MCP transports and system instructions depend on the backend's advertised capabilities. For a system prompt, `append` adds role instructions and `override` needs separate support. Send the actual assignment later with `session/prompt`. An external MCP server supplies its own tools. Each backend controls its built-in tools. [Session creation schema](https://agentclientprotocol.com/protocol/v2/schema#newsessionrequest) · [Session setup and system instructions](https://agentclientprotocol.com/protocol/v2/session-setup#system-prompt) · [Prompt lifecycle](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle)

For model and reasoning effort, the portable path is to read the backend's `configOptions` from the setup response and use `session/set_config_option` with an advertised `configId` and accepted value before the first assignment. The optional categories `model` and `thought_level` help identify these selectors. An additional draft capability, `session.options`, allows initial `configOptions` in the setup request. [Session config options](https://agentclientprotocol.com/protocol/v2/session-config-options) · [Draft initial values](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v2/draft/session-setup.mdx#initial-config-option-values-unstable)

**Design proposal.** Keep backend startup in the launch profile. Let a project agent define its desired model, reasoning effort, role instructions and external MCP server references as session defaults. Resolve those defaults the same way for a single-agent Work and each tree member. Allow a temporary member to override supported settings and report unsupported explicit selections before delivering its first assignment. These fields would extend the current configuration.

## Daemon, devices and MCP hosting

| Intent | REST or transport | CLI | MCP tool | Status |
| --- | --- | --- | --- | --- |
| Read daemon version and capabilities | `GET /api/v1/server-info` | Automatic when connecting | — | Code |
| Start the daemon | Local process | `daemon [--listen URL]` | — | Code |
| Issue a device credential | `POST /api/v1/devices` | `device create --name NAME` | — | Code |
| List devices | `GET /api/v1/devices` | `device list` | — | Code |
| Revoke a device | `POST /api/v1/devices/{deviceId}/revoke` | `device revoke ID` | — | Code |
| Import a credential on the client | Verifies with `GET /api/v1/server-info`, then writes the local keyring | `device import [--stdin]` | — | Code |
| Serve MCP on a client machine | stdio or HTTP at `/mcp` | `mcp [--stdio]` or `mcp --listen HOST:PORT` | — | Code |

Device issuance, listing and revocation use the owner's Unix socket. Management clients use that socket by default and can select a daemon with `--host URL`. The daemon's HTTP(S) listener also serves MCP at `/mcp`. Built-in and standalone MCP publish tools for the negotiated target. The Work and session Apps are available through `resources/read` at `ui://agentmux/work.html` and `ui://agentmux/session.html`. Project, agent and launch profile registration currently uses `daemon.toml`. The daemon serves the management document at `/openapi.json` and the Redoc reference at `/docs`. The CLI and standalone MCP use the generated Rust SDK. [Management router](../crates/rest/src/router.rs) · [Connection and configuration guide](cli.md) · [SDK generation](architecture.md#regenerate-the-rest-contract-and-sdk)
