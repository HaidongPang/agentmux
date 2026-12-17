# AgentMux architecture

One executable serves three entry points. On machine A, `agentmux daemon` owns the sessions, agent processes and database. A user or MCP host on A or B can operate those sessions. Closing a client leaves the daemon running.

## Layered class diagram

The executable composes three workspace members. The client translates requests, the server owns management policy and durable state, and the drivers negotiate and operate Agent connections.

![AgentMux class diagram. The CLI and MCP share ManagementApi. The server consumes StateRepository and the AgentBackend port. The ACP connector supplies the negotiated connection.](diagrams/layered-classes.svg)

[Open the vector diagram](diagrams/layered-classes.svg) · [Edit the Mermaid class diagram](diagrams/layered-classes.mmd)

| Layer | Entry points | Responsibilities |
| --- | --- | --- |
| Client | `ClientCommand`, `McpServer`, `Remote` | Translate CLI commands and MCP tools into `ManagementApi` operations. `Remote` uses the generated SDK to call a selected daemon. |
| Server | `Application`, caller-scoped `ManagementApi` implementations | Manage Work, Agent trees, messages, event intake and session supervision. Use `StateRepository` for atomic state changes and `AgentConnector` to open Agent connections. |
| Drivers | `AcpConnector`, `AcpConnection` | Run the handshake, select the v1 or v2 session protocol and translate frames to `AgentEvent` values. Prepare request correlation data before the server commits a dispatch attempt. |

`agentmux-core` defines the shared ports and domain types. Standalone CLI and MCP inject `Remote`. The daemon injects a caller-scoped implementation into the REST router and its built-in MCP frontend. The executable binds listeners and supplies the SQLite, ACP and credential implementations.

## Management REST and SDK

[The REST crate](../crates/rest/src/lib.rs) registers the runtime Axum handlers and their OpenAPI metadata together. Every handler receives a `ManagementApi` from daemon authentication. The REST crate converts HTTP requests and SSE frames at the boundary. Device operations, event observation and persistence belong to the daemon. The standalone exporter uses the same router and emits the contract served at `/openapi.json`. The documentation router serves Redoc at `/docs` over Unix sockets and HTTP(S). It embeds the standalone bundle and license from [Redoc CE 3.3.0](https://www.npmjs.com/package/redoc/v/3.3.0) in the executable. The asset preparation command checks the pinned Redoc package integrity and inlines its footer badges for offline display. The page reads the live OpenAPI document from the same listener.

The CLI and standalone MCP relay use the [generated Rust SDK](../crates/sdk/) over a Unix socket, HTTP or HTTPS. The shared client validates the daemon release header before decoding a response. The HTTP layer and built-in MCP hand submissions to the same daemon implementation for registration before dispatch.

[utoipa-axum](https://docs.rs/utoipa-axum/latest/utoipa_axum/) · [Rust SDK generation](https://openapi-generator.tech/docs/generators/rust/) · [rmcp HTTP service](https://github.com/modelcontextprotocol/rust-sdk#stateless-streamable-http)

The operation registry names requests by verb and resource, such as `ListWorks` and `CreateWork`. The exported OpenAPI operation ID drives the SDK name, request wrapper, JSON body and response. Shared schemas retain their own type names. See the [operation map](api-map.md#operation-names) for REST, CLI and MCP spellings.

### Regenerate the REST contract and SDK

Run the generator with Java, Rustfmt and the [OpenAPI Generator CLI 7.17.0 JAR](https://repo.maven.apache.org/maven2/org/openapitools/openapi-generator-cli/7.17.0/). It exports the OpenAPI JSON, renders the SDK operation bindings and models, then formats the Rust output. During SDK generation, the script assigns all operations to one Rust module. The published specification uses resource tags to drive Redoc’s navigation. A normal locked build uses the checked-in SDK sources and locally prepared web assets. Regeneration can also save a local copy of the OpenAPI document for tooling.

```sh
OPENAPI_GENERATOR_JAR=/path/to/openapi-generator-cli-7.17.0.jar tooling/generate-sdk.sh
OPENAPI_GENERATOR_JAR=/path/to/openapi-generator-cli-7.17.0.jar tooling/generate-sdk.sh --check
```

## Runtime topology

```mermaid
---
config:
  flowchart:
    nodeSpacing: 36
    rankSpacing: 32
    padding: 12
    wrappingWidth: 232
    subGraphTitleMargin:
      top: 2
      bottom: 10
---
flowchart TB
    accTitle: AgentMux runtime topology and MCP entry points
    accDescr: One executable supplies all entry points. Clients use the management API over a Unix socket or HTTP(S). An MCP host connects to the standalone frontend or the daemon. The daemon manages sessions through ACP. A Work owns a live Agent tree and a bound workspace. Normalized project events enter the subscription queue and attach work to a correlated Work. Entries have a delivery for each selected member session.

    subgraph clients["Client"]
        human["Terminal user"]
        host["MCP host with optional App UI"]
        subgraph binary["agentmux client process"]
            cmd["Management CLI"]
            relay["agentmux mcp"]
        end
        human --> cmd
        host -->|stdio or HTTP /mcp| relay
    end

    subgraph management["Daemon management · agentmux daemon"]
        api["Management REST · Unix socket / HTTP(S)"]
        builtin["Built-in MCP · HTTP(S) /mcp"]
        core["ManagementApi"]
        sessions["Session management"]
        work["Work · workspace, result and closure"]
        tree["Agent tree · member directory"]
        messages["Member messages and delivery evidence"]
        intake["Normalized events and subscriptions"]
        db[("agentmux.db · events and snapshots")]
        api --> core
        builtin --> core
        core --> sessions
        core <-->|start, read, publish, close| work
        core <-->|read and edit topology| tree
        core --> intake
        core --> messages
        intake -->|select or create by correlation| work
        intake --> db
        tree -->|member sessions and deliveries| sessions
        work -->|owns| tree
        tree <--> db
        messages -->|durable input queue| sessions
        messages <--> db
        sessions --> db
        work <--> db
    end

    subgraph access["Agent access"]
        direction LR
        acp["Launcher and ACP client"]
        native["Native v2 agent"]
        adapter["Stateful v1 backend"]
        legacy["v1 agent"]
        acp -->|ACP v2| native
        acp --> adapter -->|ACP v1| legacy
    end

    cmd --> api
    relay --> api
    host -->|direct connection| builtin
    sessions -->|shared session semantics| access
    %% Keep Agent access below the daemon layer.
    db ~~~ access

    classDef entry fill:#eaf4fd,stroke:#316583,color:#172e43
    classDef managed fill:#e6f4ef,stroke:#327266,color:#153e36
    classDef driver fill:#f1edfb,stroke:#716093,color:#382854
    classDef agent fill:#f7f8fa,stroke:#707e8b,color:#263541
    class cmd,relay entry
    class api,builtin,core,sessions,work,tree,intake,db managed
    class acp,adapter driver
    class human,host,native,legacy agent
    style clients fill:transparent,stroke:#7290a5,stroke-width:1.5px
    style binary fill:transparent,stroke:#66859b,stroke-dasharray:4 3
    style management fill:transparent,stroke:#6a9689,stroke-width:1.5px
    style access fill:transparent,stroke:#978aaa,stroke-width:1.5px
```

The launcher and ACP client run with the daemon. Project paths, SQLite and agent execution all belong to the selected daemon's machine. A remote client can disconnect or change frontends and resume observation by cursor on the same daemon.

## Source layout

```text
agentmux/
├── src/
│   ├── main.rs           Single executable entry point
│   ├── config/           Daemon configuration
│   └── bootstrap/       Dependency assembly, auth and Unix/TCP listeners
├── crates/
│   ├── client/src/
│   │   ├── cli/          Commands, terminal rendering and watch
│   │   ├── mcp/          Tools, transports and embedded App resources
│   │   └── remote/       ManagementApi over the generated SDK
│   ├── server/src/
│   │   ├── application/  Management dispatch and caller-scoped access
│   │   ├── work/         Work lifecycle, workspace selection and results
│   │   ├── tree/         Agent topology and member registration
│   │   ├── messaging/    Addressed messages and durable delivery
│   │   ├── observation/  Event pages and subscriptions
│   │   ├── session/      Session supervision, dispatch and interactions
│   │   ├── intake/       Event subscriptions and Work correlation
│   │   ├── member/       Scoped collaboration credentials and access
│   │   └── workspace/    Filesystem and Git worktree operations
│   ├── drivers/src/acp/  Stdio transport, negotiation and v1/v2 behavior
│   ├── core/src/         Domain types and management, storage and driver ports
│   ├── rest/             Axum handlers, SSE framing and OpenAPI exporter
│   ├── sdk/              Generated Rust client and response-header validation
│   └── store/            SQLite transactions, migrations and recovery records
└── mcp-app/              TypeScript views and build scripts
```

The [client manifest](../crates/client/Cargo.toml) declares the core and SDK as its AgentMux dependencies. The [server manifest](../crates/server/Cargo.toml) declares the core and receives storage and Agent implementations from the [daemon bootstrap](../src/bootstrap/daemon/mod.rs). The [REST exporter](../crates/rest/src/bin/export-openapi.rs) can build independently of the binary and generated SDK.

| Boundary | Source | Responsibility |
| --- | --- | --- |
| Client | [CLI](../crates/client/src/cli/mod.rs), [remote client](../crates/client/src/remote/mod.rs), [MCP](../crates/client/src/mcp/server.rs) | Translate commands and tools into shared management operations. |
| Management API | [Contract](../crates/core/src/management.rs), [REST handlers](../crates/rest/src/router.rs), [application](../crates/server/src/application/mod.rs) | REST frames HTTP and the server authorizes and executes operations. |
| Driver | [Port](../crates/core/src/driver.rs), [ACP connector](../crates/drivers/src/acp/mod.rs), [supervision](../crates/server/src/session/mod.rs) | The driver prepares requests and normalizes incoming events. The server owns durable dispatch and recovery. |
| Persistence | [Port](../crates/core/src/persistence.rs), [SQLite store](../crates/store/src/lib.rs), [migrations](../crates/store/src/migration.rs) | Persist Works, members, inputs, approvals, session state and observation history. |
| MCP App | [TypeScript views](../mcp-app/src/), [resource registration](../crates/client/src/mcp/app.rs) | Show a Work or open a session with interaction controls. |

## Client access

| Caller | Connection | Listener |
| --- | --- | --- |
| Terminal user | Management command to daemon management REST | The daemon listens on a Unix socket or HTTP(S). |
| MCP host using the daemon directly | `https://daemon.example:8443/mcp` | The daemon's HTTP(S) listener serves the built-in frontend. |
| MCP host using stdio | Host starts `agentmux mcp`, which connects to the selected daemon | The host exchanges MCP messages with its local subprocess over stdio. |
| MCP host using a bridge | `http://bridge.example:8787/mcp` | `agentmux mcp --listen HOST:PORT` exposes MCP tools and App resources on the client machine. |

App-capable hosts read `ui://agentmux/work.html` for a Work card or `ui://agentmux/session.html` for a session card. Other hosts call the same tools directly. HTTP MCP uses Streamable HTTP. The remote bridge enforces its inbound caller's scope even when it connects to the daemon over a local socket. [MCP transports](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) · [MCP Apps](https://modelcontextprotocol.io/extensions/apps/overview)

### MCP App build

The Work view reads the current member tree, latest Entry delivery statuses and published conclusion. The session view handles follow-up input and pending interactions. Both use the MCP Apps TypeScript SDK for the host connection. Their self-contained HTML in `mcp-app/dist/` is embedded when Rust builds the binary. [MCP Apps SDK](https://apps.extensions.modelcontextprotocol.io/api/)

```sh
npm --prefix mcp-app ci
npm --prefix mcp-app run build
npm --prefix mcp-app run check
```

Run `python3 tooling/prepare-assets.py` before Cargo to generate the embedded App bundles and prepare Redoc.

## Daemon management

The daemon listens on the local Unix socket by default. HTTP, HTTPS or both can run alongside it. Each network address serves management REST and `/mcp`. Use a base URL such as `https://daemon.example:8443` for `agentmux --host` and the full `/mcp` URL for a direct MCP host.

A caller can open two independent reviews in chat, leave and answer an approval from a terminal. The daemon holds the ACP connection, outstanding approval and persistent session ID. The caller owns agent selection, task assignment and synthesis. The agent and its harness own model context, tool execution and background work.

| Object | Stable identity | Authoritative fact |
| --- | --- | --- |
| Project and Agent | `projectId` scopes a stable `agentId`. An agent can have multiple sessions. | Project path, launch profile and effective configuration revision. Reused display names keep distinct identities. |
| Session | A platform `sessionId` maps to a particular backend session. | The daemon owns the mapping. The backend must resume and synchronize successfully before the caller can continue its model context. |
| Submission | `submissionId`, request key, content digest and the accepted `messageId`. | The daemon records the attempt. Acceptance requires evidence of insertion. Execution progress arrives separately. |
| Interaction | `interactionId` bound to the original connection generation and RPC request. | The daemon atomically selects the first valid answer and records its delivery. Losing the connection invalidates the request. |
| Observation | Committed `seq`, session and entity identity. | The daemon can reconstruct observed messages, tools and interactions. It reports model execution from backend evidence. |

Short transactions serialize state changes while I/O, cancellation, approvals and observation can proceed independently. Each transaction updates its business record and current view with the event. Readers resume by durable cursor even if a wakeup is lost. SQLite WAL and large payloads live on the daemon host.

Project policy controls directories, launch commands, permissions and credential references. The Unix socket restricts access to the local owner. Network endpoints authorize the authenticated caller. On startup the daemon locks the data directory and checks or migrates `~/.agentmux/agentmux.db` before binding listeners or restarting agents. [Session behavior](session-contract.md)

## Agent tree management

A Work can own a live tree at `/api/works/{workId}/tree`. Create or replace it with PUT, read it with GET and remove it with DELETE. The node collection supports discovery and new members. A node PATCH can move a complete branch with its IDs and conversations intact. The subtree URI addresses a root and all descendants for inspection or pruning. These routes are served directly under `/api`. [Resource model, examples and CLI/MCP mapping](agent-tree-api.md)

## Work workspace

Choose one workspace when starting a Work. Use `existing` to give the members access to a checkout or directory already in use, including its uncommitted changes. Use `managed` when the daemon should prepare an independent checkout for this Work.

| Mode | Where the member runs | Who owns the directory |
| --- | --- | --- |
| `existing` | An existing directory on the daemon host. Multiple Works can select it and share file changes. | The user manages the directory and its contents. AgentMux never removes it. |
| `managed` | A Git worktree that the daemon creates for this Work under the Project's managed root. | The daemon records what it provisioned and reclaims only that checkout. |

An explicit workspace selection takes precedence over the Project default. If the Project sets no default, the Work uses the existing Project root. A Project can choose `managed` as its default when its workloads need independent checkouts. Only a Project whose `daemon.toml` entry sets `workspace.managed_root` offers managed workspaces. [Project configuration](cli.md#configure-managed-workspaces)

**Existing directory.** Resolve the absolute path on the daemon host, symlinks included, before recording the Work. The real directory must lie inside the Project root and pass the launch policy. It cannot lie inside the managed root of any Project. A relative path, a missing directory and a path that leaves the Project are refused before a Work or an agent process exists.

**Managed checkout.** The Project root must be the top level of a Git work tree that has a commit. The daemon records a reservation at `<managed_root>/<workId>`. Outside any database transaction it then runs `git worktree add` for the Project's current `HEAD` commit on a new branch `agentmux/work-<workId>`. Git runs from a fixed argument vector with no shell and with repository hooks disabled. Uncommitted changes in the Project root stay there. The daemon binds the checkout only after confirming it is a real directory directly under the managed root and a work tree of the Project's repository. The stored ownership record holds the provider, managed root, repository, branch, base commit and the directory's device and inode. An unavailable provider refuses the request before anything is recorded. A failure after the reservation is recorded on the Work as `failed` or `unknown`. No member starts and no other directory is tried.

**Binding.** The Work, its member session, that session's open operation and the first input are committed together, at creation for `existing` and when the checkout is bound for `managed`. A retry with the same request key reads that record. Each member's process and its ACP session use the stored directory as `cwd`. The session's launch carries a grant for that one Work. The daemon rechecks it at every open and resume against the Work record, the canonical path, the Project root or the managed root configured now, and a managed checkout's device and inode. A missing, moved or replaced directory is reported. The daemon never substitutes another one. A session opened directly still runs in the Project root.

**Cleanup.** Closing a Work leaves an `existing` directory alone. The daemon removes a managed checkout only after every check passes.

- The Work is closed and the Project's `retention_seconds` have elapsed since closure.
- Every member session, including sessions retained after removing members, has released the directory. The daemon observed the exit of every attached backend process.
- The directory is the provisioned checkout, unchanged in identity, under the managed root the Project configures now.
- The checkout has no modified, staged, untracked or ignored file. Its `HEAD` is on a branch, or on a commit that a branch, tag or remote-tracking branch still reaches.

Removal is `git worktree remove` without force, so Git itself refuses a checkout that gained tracked or untracked changes after the check. The Work's branch is deleted only while it still points at its base commit.

**Ignored files.** A file that Git ignores, such as a log or build output, exists only in this checkout. Git reports such a tree as clean and deletes the file with it. The daemon therefore lists ignored files in its own check and keeps the checkout as `dirty` with the files as evidence. An external process that writes an ignored file after this check can still race Git's removal.

**Backend use.** The daemon records a launch for a Work member before it starts the backend process, so the record exists even when the daemon dies before the agent answers `initialize`. It records the release when it has seen every process of that launch exit. A launch that fails before it connects is released the same way. A launch that begins while an earlier one has no recorded exit marks the Work permanently, because a later observed exit says nothing about the earlier process.

| Cleanup state | Reasons | What happens next |
| --- | --- | --- |
| `retained` | `user_owned`, `not_provisioned`, `unverified` | Nothing is reclaimed. The directory belongs to the user, or provisioning left nothing the daemon can prove is its own. |
| `pending` | `awaiting_release`, `active`, `retention`, `provisioning` | The daemon checks again at startup and every few seconds. |
| `removing` | `verified` | The checks passed and removal is under way. The checkout no longer authorizes a launch. |
| `blocked` | `dirty`, `replaced`, `foreign`, `missing`, `unverified`, `provider_failed` | The directory stays as it is and the snapshot carries the evidence. An explicit `work close` checks again. |
| `removed` | `clean` | Git removed the checkout. The snapshot keeps the evidence and no longer publishes a path. |

A daemon that stops abruptly has not observed its agents exit, and those processes can outlive it inside the checkout. After the restart such a checkout reports `blocked` with `unverified`, and it stays that way. Resuming the member, closing it and restarting the daemon gracefully do not change the decision. The user confirms that no process uses the directory and removes it by hand.

**Remaining target.** Per-member directory overrides remain a target. Purging Work records after retention and providers other than Git worktrees are not implemented. [Workspace request](api-map.md#work-and-input) · [CLI examples](cli.md#use-an-existing-directory-for-a-work) · [Recorded checks](delivery.md#work-workspace-slice)

## Work results and closure

A Work groups one assignment, its Agent instances and its inputs. For a ticket investigation, members can verify different parts of the report and the designated member can publish the conclusion for the whole Work. A caller can read that conclusion by Work ID while the investigation stays open for a follow-up.

| Operation | Management REST | CLI | MCP |
| --- | --- | --- | --- |
| Start or read a Work | `POST /api/works` or `GET /api/works/{workId}` | `agentmux work create` or `agentmux work get WORK` | `agentmux_create_work` or `agentmux_get_work` |
| Publish or revise the conclusion | `PATCH /api/works/{workId}` | `agentmux work update-result WORK --text TEXT` | `agentmux_update_work_result` |
| Close the Work | `POST /api/works/{workId}/close` | `agentmux work close WORK` | `agentmux_close_work` |

The snapshot includes the project, workspace, `treeHref`, `revision`, `latestEntryId` and `result`. A new Work has a null result. A published result includes its text, author, time and latest input Entry at the reviewed revision. Peer messages have separate delivery records and leave `latestEntryId` pointing to the latest round of Work input. A follow-up advances that pointer and preserves the last published conclusion.

The owner can publish and close through any management frontend. A TreeSpec can also name one `resultMemberKey` when creating a tree. A connected session whose member ID matches that designation can publish and close its Work from the member tools.

The PATCH body carries `result.text`. Send the observed Work ETag in `If-Match` and a request key in `Idempotency-Key`. CLI `--if-revision` and MCP `expectedRevision` can pin the write. If omitted, those frontends observe the revision before submitting. A matching retry returns the recorded receipt. Changing the text under the same key returns 409. A fresh write against an old revision returns 412.

Closure records the caller and time, ends Work intake and preserves the conclusion and audit records. The daemon cancels unclaimed Work deliveries and registered opens. Claimed deliveries, pending approvals and backend callbacks retain their own outcomes. Use session-level cancellation or closure to stop a backend. Closing an already closed Work retries eligible managed workspace cleanup. After closure, a new normalized event for the same business key can create a new Work. Replaying the original event retains its original disposition.

## Member discovery and messaging

ACP session setup gives a connected Work member a local stdio MCP relay. ACP v1 supports this transport. For v2 the daemon checks the advertised `session.mcp.stdio` capability. The relay uses a daemon-issued credential scoped to the Work, member ID and live connection. It exposes the current directory and inbox through the same management boundary. Disconnect, node retirement and Work closure invalidate the membership. A later connection receives a fresh credential. The scoped relay enforces membership for its API calls. Backends run as the daemon user and share that user's operating-system permissions.

A member looks up peers with `agentmux_list_tree_nodes`. Each read reflects the committed live tree, including new members. Send to a peer by `agentInstanceId` regardless of its position in the tree. The daemon records the authenticated sender and recipient with the message, registers a durable delivery and passes the input to the recipient's ACP session. The receipt separates message admission from backend acceptance. An inbox read returns up to 100 records and a continuation cursor. A member can read its own inbox and individually inspect messages it sent or received. The owner can inspect the whole Work mailbox. [REST, CLI and MCP bindings](api-map.md#messages-and-tasks)

## Project event intake

The authenticated event route writes the normalized envelope and a disposition for each configured subscription before responding. A daemon worker drains pending decisions. Matching uses source and type. The resulting correlation key is unique among active Works in the Project. The transaction that selects or creates a Work also pins it to the subscription disposition.

A selected Work receives one Entry using the disposition as its idempotency scope. The worker can resume a pending disposition after restart, with its existing Work and Entry when already recorded. A backend acceptance remains an observed session event. A result from another Project or a second Work for the same active correlation is outside that assignment. [Event configuration and examples](cli.md#configure-event-subscriptions)

## Agent access

The local launcher resolves real paths, verifies the working directory and starts the registered executable with an argument array. The ACP connection owns stdio, authentication, capabilities, RPC IDs and a monotonically changing connection generation. A shared process exit affects all sessions bound to it. A project that requires read-only access accepts only a backend that can enforce that policy.

**Native v2.** Negotiate the version and capabilities during `initialize`. Protocol traffic uses stdout and diagnostics use stderr. Expose optional controls and parent/child relationships only when the agent reports them. Successful `session/prompt` confirms insertion. Tool execution and the foreground stop reason arrive in later updates. [Initialization](https://agentclientprotocol.com/protocol/v2/initialization) · [Transport](https://agentclientprotocol.com/protocol/v2/transports) · [Session management](https://agentclientprotocol.com/protocol/v2/session-setup)

**Stateful v1.** A v1 prompt normally returns at the end of a turn. The adapter supplies the shared session semantics in four steps.

1. Commit the inserted message and request key before acknowledging it to the caller.
2. Dispatch in insertion order within a session. Record the dispatch boundary. Other sessions, updates and reverse requests remain independent during a long turn.
3. Translate actual messages, tool updates, stop reasons and supported file or terminal callbacks. Cancelling queued work preserves the history of messages already inserted.
4. Restore the adapter's mapping, history and dispatch queue on restart. If the backend has lost the model context, keep the history readable and report that execution cannot resume. The adapter and management each own their records even when both commit in the same SQLite file.

The v1 adapter runs in the daemon process. Agents run as separate processes on the daemon machine. Starting agents on a third machine would require a remote launcher. [v1 prompt turn](https://agentclientprotocol.com/protocol/v1/prompt-turn) · [v2 prompt lifecycle](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle) · [Acceptance evidence](delivery.md)
