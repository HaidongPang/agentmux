# AgentMux technical design

**Approved target.** Each platform ships one Rust executable, `agentmux`. One owner can operate a daemon across machines. The management REST adapter uses **Axum + utoipa**, with **utoipa-axum** to register routes and generate OpenAPI. OpenAPI Generator produces the Rust client SDK. The daemon owns the SQLite WAL database and ACP connections. The [delivery record](../../../docs/delivery.md#verified-implementation) identifies what the existing baseline has exercised. The new REST contract and SDK have their own acceptance criteria below.

[Layered class diagram](#layered-class-diagram) · [REST and SDK](#management-rest-and-sdk) · [Configuration](#role-specific-configuration) · [Agent access](#agent-protocol-access) · [Storage](#management-database) · [Operation tree](#management-api-and-command-tree) · [Field dictionary](#database-field-dictionary)

## Context

Open a session from a terminal, from the daemon's HTTP(S) `/mcp`, or through `agentmux mcp` over stdio or HTTP. An authorized caller can take over on another device after the original host exits. The daemon holds approval responders and execution bindings. Each device has its own connection settings and revocable identity. The owner configures project directories, execution policies and agent credentials. Agents and their harnesses own model context and tool execution. The caller assigns work and combines results. This release has one owner per daemon. [Architecture](../../../docs/architecture.md) · [Session contract](../../../docs/session-contract.md)

## Decisions

### Layered class diagram

![The approved Client, daemon management and Agent access class hierarchy.](../../../docs/diagrams/layered-classes.svg)

[Editable Mermaid source](../../../docs/diagrams/layered-classes.mmd) · [Class responsibilities and runtime topology](../../../docs/architecture.md#layered-class-diagram)

| Boundary | Implementations | Direction of dependency |
| --- | --- | --- |
| Client | `ClientCommand`, `McpServer` | Both translate frontend input into management operations and depend on the shared `ManagementApi`. |
| `ManagementApi` | `Remote`, caller-scoped implementations from `Application` | The remote implementation uses the generated SDK. The daemon supplies the local implementation to its built-in MCP frontend and REST router. |
| `StateRepository` | `Store` | Application services use atomic repository operations. The executable supplies the SQLite implementation. |
| `AgentConnector` and `AgentBackend` | `AcpConnector`, `AcpConnection` | The ACP driver selects a v1 or v2 session protocol. The server uses prepared calls and typed incoming events to supervise sessions. |

The workspace uses separate `client`, `server` and `drivers` crates. The executable owns listener setup and dependency assembly. See the [source layout](../../../docs/architecture.md#source-layout) for the crate-to-source map.

### Management REST and SDK

**Decision.** Host the resource-oriented management API with Axum. Keep method, path, operation ID, wire DTOs, status codes, typed errors and event content types in its REST adapter. Register runtime handlers and their schemas together with `utoipa_axum::OpenApiRouter`. The same registry exports the OpenAPI document. The handlers live in `agentmux-rest` and receive the core `ManagementApi` from daemon authentication. Official rmcp exposes a Tower service that Axum can mount at `/mcp` on the daemon's existing network listener. Axum supports both TCP and Unix listeners. [utoipa-axum](https://docs.rs/utoipa-axum/latest/utoipa_axum/) · [Axum listeners](https://docs.rs/axum/latest/axum/serve/trait.Listener.html) · [rmcp HTTP service](https://github.com/modelcontextprotocol/rust-sdk#stateless-streamable-http)

**Build.** Export the OpenAPI document from the registered router and generate the typed Rust client using OpenAPI Generator with its reqwest transport. Building the document should require neither a running daemon nor a database. `Remote` maps domain requests and replies and configures authentication, TLS trust, Unix-socket transport and streamed event decoding at the client boundary. Keep Axum extractors, utoipa annotations and generated client types out of the shared management and agent contracts. [Rust SDK generator](https://openapi-generator.tech/docs/generators/rust/)

**Runtime.** For `POST /api/v1/sessions/{sessionId}/submissions`, a standalone CLI or MCP call flows through `Remote`, the generated SDK and the REST router to `Application`. Built-in MCP invokes the same management service in process. In both cases the server registers the request before handing it to the negotiated backend. Publishing a new REST operation does not automatically make it an MCP tool or grant access to device administration.

**Acceptance before marking implementation complete.** Export a spec with unique operation IDs, declared error/status models and JSON/SSE response types. Generate and compile the Rust SDK. Send identical input and request key through the CLI, bridge MCP and built-in MCP and obtain one submission and one downstream dispatch. Exercise the generated client's Unix socket and HTTP(S) paths, including response headers, streamed events, reconnection and refresh following `view_replaced`. Keep these results separate from previously verified CLI and MCP behavior.

### MCP hosting and caller identity

The protocol baseline evaluated on November 19, 2026 uses the official Rust SDK `rmcp 3.11.0`, the official ACP crate `agent-client-protocol 5.4.0` and its pinned schema `1.19.0`. Tokio supplies asynchronous I/O. Both MCP deployments register a single set of tools, input/output schemas, error mappings and App resources. Work tools link to the Work view. Session tools link to the session view. The TypeScript project produces checked-in HTML that the executable embeds at build time. Use `_meta.ui.resourceUri` to point to a `ui://` resource. The host fetches it with `resources/read` as `text/html;profile=mcp-app`. The embedded UI calls the host's tools and the host keeps its credentials. Verify rendering and actions in an actual host. [rmcp baseline](https://github.com/modelcontextprotocol/rust-sdk/blob/165f8fd514afb8f6d1be3e86260ee9abfce58541/crates/rmcp/README.md) · [MCP Apps specification](https://github.com/modelcontextprotocol/ext-apps/blob/6cc763a8291b1fbbca8e3844efbcea1b9162b5a5/specification/2026-01-26/apps.mdx)

The daemon serves the same management handlers over its Unix socket and network listeners. Every HTTP(S) listener also hosts built-in MCP. A standalone `mcp` reads its upstream from `client.toml` or `--host`, serves stdio by default and can expose HTTP via `mcp.listen` or `--listen`. In stdio mode logs go to stderr. Keep the platform `sessionId` stable across frontends. The MCP transport handles the negotiated host revision, including the design's `2026-07-28` and `2025-11-25` targets. A transport disconnect or cancellation of an MCP request ends that request or observation. Management SSE and paged MCP tools read the same durable cursor. [MCP transports](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports)

Restrict the daemon data directory and Unix socket to the local owner. Remote management uses a separately revocable 256-bit random device token. The daemon stores a purpose-bound digest. The holder keeps the plaintext in its keyring or protected configuration. The daemon can serve plain HTTP, terminate TLS with its configured certificate and key, or sit behind a TLS-terminating proxy.

Each HTTP MCP endpoint authenticates its own inbound calls and checks the applicable Origin and Host. A host supporting a preconfigured header uses a credential specific to that endpoint. Browser OAuth deployments use protected-resource discovery with an existing authorization service and check the expected issuer, owner subject and this endpoint's audience. A bridge on B authenticates its caller and contacts A with its own paired device credential or its authorized local socket. A sees the paired device when credentials are used. Keep authority within the inbound caller's scope and record device IDs for audit. [MCP authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization)

### Device pairing and plain HTTP

1. On A, the owner runs `agentmux device create --name laptop` through the local socket. Return a device ID and show the plaintext token once. Save only the digest, audience and audit metadata.
2. Transfer the token privately to B. Run `agentmux --host URL device import` with a no-echo prompt or `--stdin`. Authenticate and verify the selected server's information endpoint before storing a keyring reference. Failure preserves the previous binding.
3. Use `device list` and `device revoke ID` on A's owner socket. Revoking one credential rejects its future calls and closes its active event subscriptions. B's downstream MCP token and upstream management credential are distinct. [Pairing commands](../../../docs/cli.md#pair-a-new-device)

A and B may use a plain `http://` base URL directly. It serves management and `/mcp` without certificates. B can also serve plain HTTP MCP. HTTP and HTTPS are distinct credential targets. Plaintext exposes bearer credentials and session data to observers on that link. HTTPS or an encrypted tunnel protects an untrusted path. Configure browser OAuth hosts with an appropriate HTTPS endpoint.

### Client and daemon version negotiation

The client carries the daemon releases and management contracts it supports, including full prerelease identifiers. Product release, management contract, database schema and ACP/MCP protocol revisions are separate. The existing implementation exposes information at `GET /api/v1/server-info`. The approved resource scheme uses the management prefix shown in the [operation tree](#management-api-and-command-tree).

| Point | Rule |
| --- | --- |
| First contact | Authenticate on the selected socket or base URL. Validate the server release header before reading `apiVersion` or the permitted `tools`. Cache negotiation by target and identity. Standalone MCP advertises the intersection with its own tool definitions. |
| Every response | The outer server middleware writes `AgentMux-Server-Version` on success, authentication/routing errors, empty responses and SSE stream opening. Client middleware checks it before decoding JSON, an error payload or the first event, including after reconnect. Missing, duplicate, malformed or unsupported headers report target, HTTP status, observed release and supported releases. |
| Management write | Send the negotiated release in `AgentMux-Expected-Server-Version`. After authentication, check it before recording an operation or contacting ACP. Missing precondition returns HTTP 428. A changed release returns HTTP 412 and the actual release. |
| Release changes during use | Invalidate cached negotiation and refetch information. When an already issued write has an uncertain result, reconcile by original key or ID. Renegotiation alone never repeats the write. |

Apply the same headers over a Unix socket. Built-in HTTP MCP also returns server release information, while ordinary MCP hosts follow MCP protocol rules. The write precondition applies to management REST. For stdio MCP, the management header check happens on the upstream connection.

### Role-specific configuration

Choose the TOML file by subcommand. On the same machine both files live together. A client-only machine needs only its client configuration and has no local management database.

```text
~/.agentmux/
|-- client.toml        (management commands, agentmux mcp)
|-- daemon.toml        (agentmux daemon)
|-- agentmux.db        (agentmux daemon)
`-- payloads/          (agentmux daemon)
```

| Owner | Setting | Effect |
| --- | --- | --- |
| Daemon | `server.socket_path`, `server.listen` | Local socket and additional management HTTP(S) base URLs. Each network address also serves `/mcp`. |
| Daemon | `tls.cert_file`, `tls.key_file` | HTTPS certificate chain and private key. Device or endpoint identity still applies. |
| Daemon | `projects`, nested `profiles` and `agents` | Stable identities, project root, fixed executable/arguments, permissions and authentication references. |
| Client | `daemon.host` or `daemon.socket_path`, `daemon.credential_ref`, `daemon.ca_file` | Shared upstream for management and MCP. A credential and private CA belong to the selected base URL. |
| Client | `mcp.listen`, `mcp.inbound_credential_ref` | Optional HTTP listener and inbound identity on the client machine. Default downstream is stdio. |
| Either HTTP MCP endpoint | `mcp.oauth.issuer`, `mcp.oauth.owner_subject`, `mcp.oauth.audience` | Trusted issuer, single owner and protected resource for OAuth deployments. |
| Client | `cli.output` | Default `human` or `json` output. `--json` overrides it for management commands. |

Precedence is explicit flags, role file, then built-in values. Global `--config FILE` precedes the subcommand and selects only the configuration file. Resolve file-relative paths against its directory. A missing default file uses defaults. A missing explicit file, unreadable existing file, unknown field or invalid type reports the file and field or line on stderr before connecting or listening. Read once per process start. The default socket is `~/.agentmux/agentmux.sock`. The database resides at `~/.agentmux/agentmux.db` with external data in the adjacent `payloads/` directory.

- Repeated `agentmux daemon --listen URL` replaces the whole configured network list while retaining the Unix socket.
- Global `--host URL` and `--socket PATH` are mutually exclusive. The file equivalents `host` and `socket_path` are also mutually exclusive. Changing targets selects the new target's trust and credential binding.
- `agentmux mcp --listen HOST:PORT` and `--stdio` are mutually exclusive downstream overrides. Serving HTTP requires a verifiable inbound identity.

**A's daemon configuration.** Omit TLS settings when using only plain HTTP.

```toml
[server]
listen = ["http://daemon.example:8080", "https://daemon.example:8443"]

[tls]
cert_file = "tls/server.crt"
key_file = "tls/server.key"
```

**B's client configuration.** Pair against this HTTPS base URL first. Both `project list` and the MCP frontend use A. B exposes HTTP locally by default in this example and can select stdio with `agentmux mcp --stdio`.

```toml
[daemon]
host = "https://daemon.example:8443"
credential_ref = "keyring:agentmux/daemon-a/device-b"

[mcp]
listen = "127.0.0.1:8787"
inbound_credential_ref = "keyring:agentmux/bridge-b/inbound"
```

A keyring reference locates a local secret. Inbound credentials belong to their serving endpoint. On A, `[[projects]]` supplies stable `id`, `name` and `root`. Nested profiles declare `id`, `executable`, `argv`, `permissions` and `secret_refs`. Nested agents declare `id`, `name` and `profile_id`. Validate ownership and register the configuration atomically before serving. Reloading identical definitions reuses the revision. Changed profiles append revisions and existing sessions keep their launch snapshot. On restart the current catalog follows configured projects and agents, with historical IDs and records retained when definitions are withdrawn. SQLite owns device revocation, sessions, submissions, approvals and events. [Configuration examples](../../../docs/cli.md#register-an-agent)

### Agent protocol access

Use the ACP SDK's `unstable_protocol_v2` feature with schema revision `50672b4c`. The local launcher resolves the effective project revision and starts the fixed executable and argument array. Protocol frames use stdout and diagnostics use stderr. In `AcpConnector`, register the v1/v2 branches with `Client.protocol_connector()` and install update and reverse-request handlers before initialization and optional authentication. The SDK can reuse or reopen the channel when negotiating v1, depending on capability compatibility. Assign a fresh generation to every new physical channel. [Negotiation tests](https://github.com/agentclientprotocol/rust-sdk/blob/0fe20235100691d2aa1bc38f729e8ab156338b4f/src/agent-client-protocol/tests/protocol_v2.rs#L1820) · [SDK lifecycle](https://github.com/agentclientprotocol/rust-sdk/blob/0fe20235100691d2aa1bc38f729e8ab156338b4f/md/protocol-v2.md) · [Pinned schema](https://github.com/agentclientprotocol/agent-client-protocol/blob/50672b4ce6563a90dd0e4a82a2d3a398dc1181ee/schema/v2/schema.json)

| Backend | Insertion authority | Execution and recovery |
| --- | --- | --- |
| Native v2 | Persist the submission, forward its original key and associate the returned `messageId` with the inserted user message. Reconcile earlier updates by message identity. | Continue processing `session/update`, permissions and elicitation. Track foreground, background and submission state independently. Associate children only from backend-reported parent/child IDs. Root operations include prompt, resume and close. Expose only the controls advertised for children. [Prompt lifecycle](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle) · [Subagents](https://agentclientprotocol.com/protocol/v2/subagents) |
| Stateful v1 | Commit ordered history, stable synthetic message ID, key and FIFO entry with the management records before emitting the insertion update or receipt. | One prompt in flight per session. Other sessions can progress concurrently. Translate actual messages, tool results and stop reasons. Cancelling pending work preserves inserted history. Verify load/resume and project identity before continuing context. [v1 prompt turns](https://agentclientprotocol.com/protocol/v1/prompt-turn) · [Protocol migration](https://agentclientprotocol.com/protocol/v2/migration) |

The v1 adapter runs inside the daemon and shares its SQLite transaction. The real agent is a separate process. Use a process per active session when independent closure cannot be verified. Report closure after confirming the relevant process/work has stopped. Backends with independent close can share a process. A shared exit invalidates every session on that generation. Negotiate only supported file/terminal callbacks that enforce project policy. Explain why a launch configuration cannot honor a required directory or read-only restriction.

**Retry evidence is specific to the backend build.** Codex ACP 2.7.1-preview.3 at `0a17129c` derives message IDs from session and key, checks retained history and coalesces matching in-flight requests. The 2.7.0 release points to a different commit, `7c98a160`. Claude Agent ACP 0.108.1 documents that it accepts but ignores the key, so a resend can insert a second message. Both can negotiate v2. Check the exact build, configuration, session and retention window before replaying an uncertain native submission. [Codex preview source](https://github.com/agentclientprotocol/codex-acp/blob/0a17129cecc0f3c6577e91db81178f0141de8b00/src/AcpV2Prompt.ts) · [Stable release](https://registry.npmjs.org/@agentclientprotocol/codex-acp/2.7.0) · [Claude implementation notes](https://github.com/agentclientprotocol/claude-agent-acp/blob/e62d084e9d86ff66c30e8d1fa7fec10017da172b/README.md#experimental-acp-v2)

### Disconnects and concurrency

| Window | Required behavior |
| --- | --- |
| Crash around dispatch | Register intent and key first. Claim dispatch and record the attempt in a separate short commit before writing to the agent. Recheck original preconditions for unclaimed work. A stale cancel/close ends in conflict. A claimed operation without conclusive evidence can remain `unknown`. Reconcile by ID or original key. Matching parameters return the original record and conflicting ones fail. |
| Native prompt receipt lost | Forward the original key. Retry only with verified deduplication for this build/profile, a resumed original session and still-retained key. A fingerprint change clears verification. Keep unknown if retention is uncertain, the backend ignores the key, or absence from replay is the only evidence. A local creation key alone cannot justify opening another backend session after losing `session/new`. [Retry rules](https://github.com/agentclientprotocol/agent-client-protocol/blob/50672b4ce6563a90dd0e4a82a2d3a398dc1181ee/docs/protocol/v2/prompt-lifecycle.mdx) |
| v1 disconnect after dispatch | Preserve upstream insertion and downstream execution-unknown separately. Block later entries behind an unknown head until its outcome can be reconciled. Otherwise the owner can explicitly close and open a new session. Serialize v1 cancellation at the session control boundary, cancel undispatched prior entries, preserve inserted history and wait for in-flight stop evidence. |
| Competing answers | Persist the reverse request, typed wire ID, original connection and session or outbound parent request before notifying clients. Keep the live responder in memory. Compare-and-set `pending` to `selected` after validation. Only the winner can respond. A successful write proves local delivery to the transport. A disconnect can leave delivery unknown. |
| Agent withdraws a request | On `$/cancel_request`, match original connection, inbound direction and typed `requestId`. Atomically mark pending as withdrawn and append an event. Remove from all pending lists. A permission response returns `cancelled`. Elicitation uses `action=cancel`. Resolve races by single ownership of the original responder. Ignore unknown or already-answered IDs. [ACP cancellation](https://github.com/agentclientprotocol/agent-client-protocol/blob/50672b4ce6563a90dd0e4a82a2d3a398dc1181ee/docs/protocol/v2/cancellation.mdx) |
| Login elicitation | Bind `elicitation/create` to exactly one of `sessionId` and `requestId`. For the latter, find the project by connection and outbound attempt. Expose project-scoped pending requests through `interaction list --project P` and `agentmux_list_interactions`. Accept only negotiated, non-sensitive form fields. Display and confirm external authentication URLs according to protocol. [Elicitation](https://agentclientprotocol.com/protocol/v2/elicitation) |
| Slow prompt or concurrent control | Read continuously per connection and serialize outgoing frames. Serialize short state changes per session. Release writer transactions and session scheduling ownership before waiting for the agent, human or network. Advance `control_rev` on rebind, foreground target change or start of closure. Compare observed generation and revision before control. Stopping observation or cancelling an MCP request ends that operation only. |
| Foreground cancellation | `session/cancel` is a notification without wire ID or direct receipt. Persist a successful write before reporting sent. A live `state_update` for that connection and target showing `idle` and `stopReason=cancelled` confirms a cancelled foreground. Preserve natural completion or unknown cause. An already idle session may produce no update. Replay and reconnect cannot confirm or repeat old cancellation. |
| Resume and replay | Invalidate old generations and in-memory responders at restart. Retain operation evidence. Negotiate, authenticate and resume. Ordinary resume synchronizes current state. Explicit full history uses `replayFrom: {type: start}`. Stage history, wait for `replay_complete`, current-state sync and successful resume before switching. Interrupted replay preserves the last complete view and observation time. [Resume sequence](https://agentclientprotocol.com/protocol/v2/session-setup) |

Separate waiting tasks hold slow requests. Bound per-session and per-subscriber memory queues. Disconnect a slow observer and let it catch up by cursor while the ACP reader continues handling control and approvals. Stop accepting new writes on sustained overload or full disk. Report storage failures, mark observation gaps and synchronize on recovery.

### Management database

Schema version 4 adds `works.revision`, the conditional-write revision for the Work snapshot. `work_messages` records the Work, sender and recipient IDs, authenticated actor, request digest and payload, creation time and the single delivery Entry. Its sequence is the inbox cursor. `work_results` records the current conclusion, the reviewed input Entry, authenticated author and publication time. `work_result_writes` retains each idempotent publication receipt and digest under the Work and caller. The existing Entry and operation tables keep delivery evidence. Connection grants exist only in daemon memory.


Each daemon owns `~/.agentmux/agentmux.db`, its WAL and its private payload directory. Use `rusqlite 0.43.0` with bundled SQLite and record the engine version at release. One writer thread owns the write connection. Independent short read transactions provide snapshots. Enable foreign keys on every connection and use `synchronous=FULL` for critical records. Keep network I/O, agent writes, user prompts and SSE waits outside transactions. Hold a single-instance lock on the data directory. [SQLite WAL](https://sqlite.org/wal.html) · [Synchronous mode](https://sqlite.org/pragma.html#pragma_synchronous)

The [field dictionary](#database-field-dictionary) explains all columns. Use opaque UUIDs for business identities and UTC milliseconds for timestamps. Generations, sequence numbers and cursors use integers. Keep versioned protocol payloads separate from queryable identity, ownership and state.

| Tables | Keys and invariants |
| --- | --- |
| `store_meta`, `owner_credentials` | Exactly one store row with `0 ≤ pruned_through ≤ high_seq`. Restart and migration retain the event epoch. Explicit history reset rotates it. Each device token digest is unique and audience-bound. Preserve revoked IDs for audit. Local-socket and external-issuer identities need no team-user rows. |
| `projects`, `launch_profiles`, `agents` | Canonicalize project roots at registration and recheck on use. Each profile revision has composite key `(project_id, profile_id, rev)`. Store public environment values separately from secret references. Bind agents to a same-project revision and give `(project_id,id)` a referencable unique key. Changing human-facing names preserves identity. |
| `connections`, `sessions` | Each new physical generation has a fresh connection ID and negotiated fingerprint/capabilities. A PID is diagnostic. Uniquely map non-null backend session ID within agent and backend scope. The active connection belongs to that agent. Parent/child links stay within project and agent and disallow cycles and self-links. |
| `operations`, `rpc_attempts` | One logical operation ID doubles as `submissionId` for sends. Uniqueness of non-null `(project_id,kind,scope_id,request_key)` covers retries. A distinct key allows a new intentional input. Only outstanding outbound requests on a connection require a unique typed wire ID. Both wire-ID columns are null for notifications. |
| `interactions` | Use either a session or an outbound attempt, exactly one. Permissions require a session. Request-scoped elicitations point to a request with a wire ID on the same connection. Pending inbound IDs are unique by connection and type. Persist selection, write and uncertainty separately. |
| `events`, `view_generations`, `entity_views` | Events use `seq INTEGER PRIMARY KEY AUTOINCREMENT` with `(session_id,seq)` and `(project_id,seq)` indexes. At most one generation is building per session. Switch `sessions.active_view_gen` with its event. Entity primary key is `(session_id,gen,kind,entity_key)`. Apply typed replacement, append or merge. Unrecognized updates remain events. Late input from an old binding cannot overwrite the current generation. [SQLite row IDs](https://sqlite.org/autoinc.html) |
| `payloads` | Digest covers encoding version, media type and raw bytes. Exactly one of inline bytes and external path is present. For external data, write a private temporary file, sync, rename atomically and sync the parent before committing its DB reference. Collect unreferenced files after a grace period. Include referenced files with any database snapshot. |
| `compat_sessions`, `compat_history`, `compat_dispatch` | Store the actual v1 session ID separately from the synthetic v2 ID. Order history by `(session_id,ordinal)`. Keyed input and stable synthetic message ID remain together for the retention period. Dispatch references an inserted user message in the same session. Index `(session_id,state,input_ordinal)`. A partial unique constraint admits at most one dispatching or unknown head per session. |

Use ownership-aware composite foreign keys when project/agent IDs are duplicated. Add checks for allowed states, exclusive scopes and payload locations. Validate cross-row transitions at the single writer in the same transaction. Archiving must retain live objects, request keys and audit evidence according to their own lifetimes. Additional indexes cover `sessions(project_id,closed_at,created_at)`, `sessions(connection_id)`, `operations(status,created_at)`, `interactions(project_id,state)` and `interactions(session_id,state)`. Check integrity and query plans during acceptance.

### Five transaction boundaries

| Transaction | Commit together | After commit |
| --- | --- | --- |
| Register or claim dispatch | Check authorization, key and normalized digest. Register operation and event and reserve a platform session for open. In a separate claim commit mark the request possibly sent and create its RPC attempt. | Match replies by wire ID and generation. Bind open to backend session ID and send to message ID. Notifications record write outcome. Preserve uncertainty. |
| Insert v1 input | Allocate ordinal, write history and queue entry, and update acceptance, event and view. A duplicate key reads the original message ID. | Emit the insertion/receipt and separately claim the queue head. Record execution failure independently. |
| Choose an answer | Validate connection, scope, option/schema. Conditionally select one answer and append its event. | Send through the original responder and separately record write or unknown status. Selected answers remain queryable after a client timeout. |
| Apply an update | Append event, update entity, advance `high_seq` and update associated operation/interaction in one commit. | Notify readers to read by sequence. Buffer pre-open updates by connection and backend session until mapping is confirmed, then publish correlated updates in order. Unconfirmed records are project-scoped diagnostics. |
| Activate a replay generation | Preserve protocol order while distinguishing replay and live updates. On completed replay and current-state sync, switch the active pointer, append `view_replaced` with `viewGeneration`, and advance the watermark together. | Readers refetch snapshots. Replayed usage, notifications and approvals cause no new live side effects. Live reverse requests follow their normal path. |

A request-bearing operation moves from `registered` to `dispatching` and then `accepted`, `rejected` or `unknown`. For a sent cancel, the attempt's `finished_at` is the write time. A known unwritten notification fails. An ambiguous write is unknown. Preserve a known write even if the peer disconnects. A definitely undispatched operation may end as `cancelled_before_send`. Append an event on every transition.

Digest the operation kind, canonical parameters, actual target and ordered input blocks. Compare keys bytewise. ACP input keys have 1–255 characters. Check caller and scope before looking up a receipt. Callers must retain the key across a host timeout. A new key represents a new intent.

**Read and refresh.** Read entity snapshot, `active_view_gen` and `high_seq` in one transaction. Continue strictly after that cursor. Register a wakeup before rechecking durable state and periodically catch up. An SSE connection holds no SQLite read transaction. Persisted cursors carry instance ID, epoch, sequence and scope. CLI numeric `--after` abbreviates a cursor on the current target and scope. Re-snapshot on an expired, foreign or over-high-water cursor. Pagination advances to the actual scan position without skipping a matching undelivered event. [List/watch and expiration](https://kubernetes.io/docs/reference/using-api/api-concepts/#efficient-detection-of-changes)

Tag entity updates with their target generation. Every subscribed session reader must receive `view_replaced` even under an entity filter. End a page at that event. CLI refetches with `session get` and MCP refetches `agentmux_get_session`. Replace view and cursor together only after successful refresh. On failure keep the last applied pre-switch cursor and the pending refresh. On reconnect reread the marker or obtain a new snapshot if it was pruned.

**Retention.** Retain records by default until owner cleanup. Prune only a contiguous committed event prefix and advance `pruned_through` with it. Active views retain their payload references and `last_seq`. Active sessions, pending interactions, unknown dispatches and retained v1 keys have independent lifetimes. Check for outstanding operations before deleting an archived session, then release payloads by reference. Redact tokens, HTTP Authorization headers and agent login secrets from observations. Store required user input only in owner-private payloads.

## Risks and trade-offs

| Risk | Design response |
| --- | --- |
| SDK or protocol draft changes | Pin the SDK, Cargo lockfile and protocol fixtures together. On an update, repeat negotiation, retry, replay and reverse-request scenarios for identified backend builds. |
| An agent floods the writer | Batch compatible adjacent writes without reordering events. Bound reads, measure approval/cancellation latency and WAL growth, and return “registered” only after commit. |
| MCP host capabilities vary | Return text and structured tool results. Verify fixed-header and OAuth deployments and supported host revisions independently. Record the host, version and endpoint exercised. |
| History survives but native context is gone | Keep history readable and report context unavailable. Actual continuation requires successful backend restoration. |

## Migration plan

### Database startup and migration

Users install or replace the binary through mise or another external tool. On the next daemon start, take the exclusive data-directory lock and read `PRAGMA user_version` before mutating an existing `~/.agentmux/agentmux.db`. Confirm the required tables, including `store_meta`, for a nonempty database. The integer denotes the application schema version. Only after startup checks succeed may the daemon register configuration, start listeners, recover agents or dispatch work. CLI and standalone MCP remain management clients. [SQLite user_version](https://www.sqlite.org/pragma.html#pragma_user_version)

| Database found | Behavior |
| --- | --- |
| Missing, or verified empty with version zero | Create tables, constraints and initial rows and set the target schema version in one transaction. |
| Recognized current schema | Start with existing sessions, cursors, revocations and submission records. |
| Supported older schema | Apply all missing migrations in one transaction, verify foreign keys and other constraints, write the target version and commit. A pre-commit crash or failure rolls back the entire transaction. Restart retries from the last committed state. |
| Newer schema, incomplete migration path or unknown nonempty database | Leave the database intact and exit with path, detected version when readable and supported range. |

In-place migration retains `instance_id`, `stream_epoch`, cursors, credential revocations and delivery evidence. Normal recovery handles outstanding backend work after migration. No manual migration command or pre-upgrade backup is required. A separately initiated disaster recovery from an older database and its referenced payloads restores the state at that earlier point. The database alone cannot identify an external replacement. Reconcile pending dispatch, device revocations and event epoch in that case.

### First-release acceptance

[Delivery and acceptance](../../../docs/delivery.md) records outcomes and environment limits. The criteria below identify evidence to collect. Passing a fixture scenario establishes only that scenario.

| Area | Required evidence |
| --- | --- |
| One executable and both MCP entry points | On A serve socket, HTTP and HTTPS. On B operate A with the platform binary. Discover tools, invoke an actual operation and read the same App URI in direct MCP and all four upstream socket/network and downstream stdio/HTTP combinations. |
| Configuration and updates | Start A from `daemon.toml` and B from `client.toml` only. Verify implicit and explicit files, invalid settings, whole-list listener overrides, target-specific credentials and unchanged profile revisions across reloads. A client-only machine creates no database. Cover supported schema jumps, unknown/newer databases and interrupted migration before commit. |
| Pairing and isolation | Pair from empty configuration over plain HTTP using the local owner socket on A. Exercise both MCP endpoints. Reject a bridge token presented to the daemon, unauthenticated inbound access and a revoked device, including active subscriptions. The owner's local access continues. Repeat discovery/audience checks for OAuth hosts. |
| Response versions | Exercise success, empty, 401, 5xx, SSE opening/reconnection, missing or repeated header and unrecognized version. Stop before decoding invalid responses. Switch releases between info and send, then check for 412 with no operation or ACP dispatch. |
| Input idempotency and v1 ordering | Lose native prompt receipts on Codex 2.7.1-preview.3 and Claude 0.108.1. Verify original key/message and unique insertion for the positive case and unknown without redispatch for an unverified outcome. Test concurrent identical keys, same key/different arguments, new key/identical content and lost open receipt. Interrupt v1 before insertion, after insertion, after claim and before downstream return. Check the queue head, durable history and independent session/approval progress. |
| Reverse requests and controls | Race answers, withdraw an approval, elicit input during login, repeat numeric/string wire IDs on new connections and stop a process shared by sessions. Check the actual responder and all affected sessions. For cancel, capture a notification without `id`, then test cancelled idle, natural completion, already idle and post-write disconnect. |
| Replay and observation | Open an old snapshot after the new generation has received missing history. Both SSE and paged MCP must receive the switch and replace their cursor with the new snapshot's. Recovered and subsequent live messages each appear once. Interrupt refresh and replay separately. Test slow consumers, early updates, full disk, payload integrity and no duplicate effects at the replay/live boundary. |

## Domain hierarchy

Each session belongs to one agent in one project. A logical agent can open multiple sessions and a connection can carry multiple sessions. Resume may attach a new connection. Login elicitations can precede a session, so pending interactions must also be discoverable by project.

```text
AgentMux
|-- Client
|   |-- agentmux CLI
|   `-- MCP host --> daemon /mcp | agentmux mcp
|-- Management (agentmux daemon)
|   |-- Project
|   |   |-- LaunchProfile --> Revision
|   |   |-- Operation (open)
|   |   `-- Agent
|   |       |-- Session
|   |       |   |-- Operation (send = Submission)
|   |       |   |-- Interaction (session scope)
|   |       |   `-- Event stream --> View generation --> Entity view
|   |       `-- ACP Connection --> RPC Attempt --> Interaction (request scope)
|   `-- Store metadata / Device credential / Payload
`-- Agent access
    |-- Native ACP v2
    `-- ACP v1 adapter --> Compat session / History / Dispatch
```

Operations record intent and disposition, events record observations in order, and views represent materialized state at a cursor. A project can emit events before any session exists. A complete replay builds a new view generation before atomically making it active.

## Management API and command tree

The [complete REST, CLI and MCP operation map](../../../docs/api-map.md) includes the runtime registry, target contracts and proposals. The session and device operations below sit alongside the target [Agent tree API](../../../docs/agent-tree-api.md) and [Work result and closure contract](../../../docs/architecture.md#work-results-and-closure). Tree creation, node moves and subtree pruning share the same management service.

Each operation defines its resource, verb, typed input, precondition and result. CLI, built-in MCP and standalone MCP share the management semantics. The session, project and device paths below match the [management router](../../../crates/rest/src/router.rs). The MCP column omits the shared `agentmux_` prefix.

```text
agentmux [GLOBAL OPTIONS]           Management HTTP                              MCP tool
|-- daemon                          start local daemon                           -
|-- project
|   `-- list                        GET  /api/projects                           list_projects
|-- session
|   |-- create                      POST /api/v1/sessions                        create_session
|   |-- list                        GET  /api/v1/sessions?projectId=P            list_sessions
|   |-- get S                       GET  /api/v1/sessions/{sessionId}             get_session
|   |-- resume S                    POST /api/v1/sessions/{sessionId}/resume     resume_session
|   |-- list-events S               GET  /api/v1/sessions/{sessionId}/events     list_session_events
|   |-- watch S                     GET  /api/v1/sessions/{sessionId}/events SSE list_session_events (paged)
|   |-- cancel S                    POST /api/v1/sessions/{sessionId}/cancel     cancel_session
|   `-- close S                     POST /api/v1/sessions/{sessionId}/close      close_session
|-- submission
|   |-- create S                    POST /api/v1/sessions/{sessionId}/submissions create_session_submission
|   `-- get U                       GET  /api/v1/submissions/{submissionId}      get_session_submission
|-- interaction
|   |-- list --project P            GET  /api/v1/interactions?projectId=P        list_interactions
|   `-- answer I                    POST /api/v1/interactions/{interactionId}/answer answer_interaction
|-- device
|   |-- create --name NAME          POST /api/v1/devices                         -
|   |-- list                        GET  /api/v1/devices                         -
|   |-- import                      local keyring + GET /api/v1/server-info     -
|   `-- revoke ID                   POST /api/v1/devices/{deviceId}/revoke       -
`-- mcp                             serve stdio or HTTP /mcp                      -
```

The global `--config FILE` selects the file for the current role. `daemon` starts the local service. Client-only `--host URL` and `--socket PATH` choose upstream. A host uses `tools/list`, `tools/call` and `resources/read` on its chosen MCP endpoint. Device creation, listing and revocation are owner-only socket operations. Device import verifies the target and saves a local credential. The information endpoint is a read-only client negotiation step. Projects and versioned launch profiles are registered from `daemon.toml`. [Role-specific configuration](#role-specific-configuration) · [Register an agent](../../../docs/cli.md#register-an-agent)

| Operation | Inputs and preconditions | Result |
| --- | --- | --- |
| ListProjects | Optionally filter by project and apply caller/project policy. | Selectable projects, agents, profiles and capabilities with unavailable-action reasons. |
| CreateSession / ListSessions | Select an authorized project and agent/profile. Determine the request key before first dispatch. List by project. | Registered creation operation and platform session ID for reconciliation, or the project's existing sessions. |
| GetSession / ResumeSession | Use the original session ID. GetSession reads a consistent daemon snapshot. ResumeSession contacts the backend. | State, pending items, binding, control revision, view generation and matching cursor. Resume also reports backend context availability and synchronization. |
| CreateSessionSubmission / GetSessionSubmission | Specify session, input and original key. Reuse the same target, key and arguments on retry. Query by submission ID. | Durable submission ID, then message ID on confirmed insertion. Conflicting key reuse fails. Read progress separately from events. |
| ListSessionEvents | Specify session and optional cursor. Watch normally obtains a snapshot first. Request `text/event-stream` for SSE or use paged JSON/MCP. | Events strictly after the cursor. Refetch a snapshot on `view_replaced` or an expired cursor. Ctrl+C ends this watcher. |
| ListInteractions / AnswerInteraction | List by project. Answer by interaction ID with an advertised option or schema-valid form on the original connection. | Login questions before session creation are visible. One valid selection and its write status are shared across callers. |
| CancelSession / CloseSession | Supply the observed connection generation and control version. A changed target produces a conflict. | Cancel reports notification sent on write, with foreground result from the corresponding update. Backend-confirmed close retains readable history. |

For example, `agentmux submission create ses_a --text 'Review error handling' --request-key k1`, a POST to `/api/v1/sessions/ses_a/submissions`, and `agentmux_create_session_submission` represent the same intent when they target the same daemon with identical arguments and key. All resolve to `operations.id` as the submission ID. Confirmed insertion sets `operations.backend_message_id`. Use `session list-events` or `agentmux_list_session_events` for subsequent progress.

## Database field dictionary

The 17 tables below describe the management design. A trailing `?` marks a nullable column. A dagger (†) marks a proposed SQL name for a field whose purpose is already specified. Payload references target `payloads.id`. Business IDs are opaque and timestamps use UTC milliseconds. See [storage invariants](#management-database) for keys, indexes and transaction boundaries.

### Projects, agents and sessions

#### `store_meta`

One row holds this daemon's event-stream progress.

| Field | Meaning |
| --- | --- |
| `instance_id` | Stable identity of this data store. Included in saved cursors and preserved across restarts. |
| `stream_epoch` | Event-history generation. Restart and in-place migration retain it. Explicit history reset replaces it and invalidates old cursors. |
| `high_seq` | Highest committed event sequence. Advance it with the event and read it in the snapshot transaction. |
| `pruned_through` | Inclusive end of the pruned contiguous prefix. A cursor behind it requires a new snapshot. |

#### `owner_credentials`

A credential the owner issues to a device. Each device can be revoked independently.

| Field | Meaning |
| --- | --- |
| `id` | Internal credential ID. Operations and selected answers retain this reference after revocation. |
| `device_name` † | Owner-supplied device name used for identification and revocation. |
| `token_digest` | Unique digest for token verification. Only the credential holder retains the plaintext token. |
| `audience` | Intended service audience. It must match the service accepting the credential. |
| `issued_at` | Issue time. |
| `expires_at?` | Expiry time when configured. |
| `revoked_at?` | Explicit revocation time. Validity also depends on expiry and audience. |

#### `projects`

A daemon-local project defines a workspace and a policy boundary. Remote clients select it by ID.

| Field | Meaning |
| --- | --- |
| `id` | Stable project ID, independent of name or directory changes. |
| `name` † | Human-readable catalog name. |
| `root_realpath` | Canonical root resolved on the daemon host. Verify launch and file-access scope against it. |
| `policy_json` | Launch and file-access policy for agents in the project. |
| `created_at` | Project registration time. |
| `archived_at?` | Archive time. Catalogs can hide the project while history retains ownership. |

#### `launch_profiles`

An immutable project launch-profile revision. The primary key is `(project_id, profile_id, rev)`.

| Field | Meaning |
| --- | --- |
| `project_id` | Project that owns the profile. |
| `profile_id` | Stable profile identifier across revisions. |
| `rev` | Revision number. Edits append a revision and existing sessions keep their original reference. |
| `name` † | Profile name shown in the catalog. |
| `executable` † | Registered agent executable that the daemon may launch. |
| `argv_json` † | Ordered argument array preserving individual argument boundaries. |
| `cwd_policy_json` † | Rules for resolving and checking the working directory within the project. |
| `env_json` † | Public environment variables that may be persisted. |
| `secret_refs_json` † | References to credentials and sensitive environment values. Resolve them at launch and retain only references in snapshots. |
| `permissions_json` † | Requested and enforceable permissions within project policy. |
| `compat_json` † | Protocol settings such as v1 resume constraints and verified native retry conditions. |
| `build_fingerprint` † | Backend build associated with verified behavior. Recheck the behavior when the fingerprint changes. |

#### `agents`

A logical agent can be selected for multiple concurrent or successive sessions.

| Field | Meaning |
| --- | --- |
| `id` | Stable agent ID, preserved across process and connection restarts. |
| `project_id` | Owning project. Referenced launch profiles must belong to it. |
| `profile_id` | Selected project-local launch profile. |
| `profile_rev` | Current profile revision, located by project, profile ID and revision. |
| `display_name` † | Name shown in the catalog, terminal and App. |
| `role` † | Role used when selecting an agent, such as reviewer. |
| `tags_json` † | Tags for searching, filtering or display. |
| `archived_at?` † | Archive time. Existing sessions retain their agent ID. |

#### `connections`

One physical ACP connection. Each new connection receives a new generation ID.

| Field | Meaning |
| --- | --- |
| `id` | Connection generation. Use it to reject late replies and stale controls. |
| `agent_id` | Logical agent served by the connection, potentially across several sessions. |
| `profile_id` | Profile used to establish the connection. The agent determines its project. |
| `profile_rev` | Profile revision in force at connection time. |
| `peer_impl` | Peer implementation details reported in the handshake, such as name and version. |
| `protocol_version` | Negotiated ACP protocol version that selects the backend implementation. |
| `capabilities_json` | Capabilities negotiated for this connection. |
| `pid?` | Local child PID for diagnostics. |
| `opened_at` | Connection registration time. |
| `ended_at?` | Time the connection was known to have ended or become invalid. |
| `end_reason?` | Known reason, such as peer exit or transport loss. |

#### `sessions`

A platform session has separate platform, backend and connection identities and can be used across clients.

| Field | Meaning |
| --- | --- |
| `id` | Public `sessionId`. May be reserved before open dispatch and survives a frontend switch or reconnect. |
| `project_id` | Project scope for queries, operations and related objects. |
| `agent_id` | Logical agent holding the execution context. |
| `profile_id` | Launch profile selected at creation. |
| `profile_rev` | Bound revision used to reconstruct the selected settings. |
| `effective_config_body` | Effective launch configuration with resolved settings and secret references. |
| `backend_scope` | Stable backend identity namespace, including account, workspace and adapter instance when applicable. |
| `backend_session_id?` | Confirmed backend session ID. May be absent before acknowledgment. For v1 this is the adapter's synthetic v2 identity. |
| `parent_id?` | Platform ID of an explicitly reported parent. Empty for roots. |
| `connection_id?` | Current ACP generation. May be absent before binding or after disconnect. |
| `lifecycle` | Platform lifecycle, such as established or closed. Views separately carry foreground and background state. |
| `control_rev` | Control target revision. Increment when rebinding, changing foreground control target or starting closure. Cancel and close check it. |
| `active_view_gen?` | Generation of the complete readable view. Switch atomically after a successful replay. May be empty before the first view. |
| `created_at` | Platform session registration time. |
| `closed_at?` | Confirmed closure time. History remains addressable by platform ID. |

### Submissions and approvals

#### `operations`

One durable logical command and its outcome. Retries across entry points resolve to this record.

| Field | Meaning |
| --- | --- |
| `id` | Logical operation ID. For input, this is also the public `submissionId`. |
| `project_id` | Authorizing project and part of the idempotency namespace. |
| `session_id?` | Associated platform session when already known. |
| `kind` | Operation such as open, send, cancel or close. Interpret status in the context of its kind. |
| `scope_id` | Idempotency scope (project for open, session for send). |
| `request_key?` | Key determined before the first attempt. Required for open and send. Retried operations match within the same kind and scope. |
| `input_digest` | Digest of normalized input parameters. Reusing a key with different parameters is a conflict. |
| `input_body?` | Payload reference for input blocks or control parameters. |
| `status` | Registration and dispatch state. For send, `accepted` means inserted. For cancel, `sent` means notification written. The foreground stop reason lives in the session view. |
| `backend_message_id?` | Message ID confirmed on insertion by the native backend or v1 adapter. Empty until confirmed. |
| `result_body?` | Structured result such as an open receipt, refusal or confirmed control outcome. |
| `expected_conn?` | ACP generation observed for a control request. Prevents applying it to a replacement connection. |
| `expected_rev?` | Observed `sessions.control_rev` used to detect a changed control target on the same connection. |
| `actor` | Authenticated caller or internal actor for audit. |
| `credential_id?` | Paired device credential, when applicable. Other authentication methods may leave it empty. |
| `created_at` | Time the intent was first recorded durably. |
| `updated_at` | Latest state or result change. |

#### `rpc_attempts`

One attempt to send a backend request or notification. Every attempt has a local ID. Only requests expecting a reply have a JSON-RPC wire ID.

| Field | Meaning |
| --- | --- |
| `id` | Internal outgoing attempt ID referenced by reverse requests or v1 dispatch records. |
| `connection_id` | ACP generation actually used for this attempt. |
| `operation_id?` | Originating platform operation, if any. Authentication can issue internal RPCs. |
| `session_id?` | Session when known. Open and authentication can precede session association. |
| `method` | Outbound ACP method, such as `session/new` or `session/prompt`. |
| `rpc_id_kind?` | Numeric or string JSON-RPC ID type for requests. Empty for notifications such as `session/cancel`. |
| `rpc_id_value?` | Request ID value. Match by value, type, connection and direction. Empty with the type for notifications. |
| `phase` | Attempt phase. A request can await a reply. A notification ends as written, failed or unknown. |
| `started_at` | Time recording of the attempt began. |
| `finished_at?` | Time the attempt reached recorded completion, failure or interruption. |
| `error?` | Known error or interruption for this attempt, distinct from the logical operation's outcome. |

#### `interactions`

An inbound agent request such as a permission prompt or login elicitation.

| Field | Meaning |
| --- | --- |
| `id` | Public `interactionId` used by CLI and MCP to answer the same request. |
| `project_id` | Project allowed to view and answer. Enables queries before a session exists. |
| `connection_id` | Originating ACP generation. Only the original request on this connection may receive the answer. |
| `inbound_id_kind` | JSON-RPC ID type of this inbound request. |
| `inbound_id_value` | Wire ID of the inbound request. IDs in the opposite direction match independently. |
| `kind` | Request type, such as permission or structured elicitation, determines validation. |
| `session_id?` | Session-level scope. Exactly one of this field and `parent_attempt_id` is set. |
| `parent_attempt_id?` | Outbound attempt on this connection for request-scoped elicitation, such as authentication before session creation. |
| `question_body` | Question, options or form schema. Redact sensitive authentication material from audit data. |
| `state` | Disposition, including pending, selected, withdrawn by the agent and delivery unknown. |
| `selected_by?` | Identity whose valid answer was first selected atomically. |
| `credential_id?` | Paired device credential used to answer, when applicable. |
| `answer_body?` | Selected option or persistable schema-validated answer. |
| `selected_at?` | Time the unique selected answer was committed. |
| `written_at?` | Time the daemon confirmed writing the answer to the original connection. Subsequent events establish what the agent did. |

### Events, snapshots and payloads

#### `events`

Append-only observations in daemon receipt order. Sessions and projects page over a database-wide sequence.

| Field | Meaning |
| --- | --- |
| `seq` | Autoincrement integer primary key and watermark. Gaps are allowed. Resume strictly after the cursor. |
| `project_id` | Owning project for authorization and scoped reads. |
| `agent_id?` | Associated logical agent, when known. |
| `session_id?` | Platform session, when mapped. A notification before the open receipt can have no mapping yet. |
| `connection_id?` | ACP generation that observed the wire action. Optional for platform-only events. |
| `operation_id?` | Associated operation when supported by evidence, such as registered input. |
| `interaction_id?` | Associated reverse request when supported by evidence, such as selection of an approval. |
| `backend_session_id?` | Backend session ID known at observation, possibly before platform mapping. |
| `source` | One of management, native v2 or the v1 adapter. |
| `delivery_mode` | Live or replay delivery, used to govern notifications and counter updates. |
| `kind` | Specific observation type, such as message update, selected interaction or `view_replaced`. |
| `entity_kind?` | Entity class, such as message, tool call or background activity. |
| `entity_key?` | Stable key within the entity class and session. |
| `received_at` | Time the daemon received or generated this observation. |
| `wire_revision?` | Protocol revision used to interpret a wire event. Optional for management-only events. |
| `body` | Immutable structured content. Entity updates carry their target `viewGeneration`. The `view_replaced` event identifies the new active generation. |

#### `view_generations`

One snapshot build for a session. Readers use the previous complete generation while replay builds a replacement.

| Field | Meaning |
| --- | --- |
| `session_id` | Owning session and first component of the primary key. |
| `gen` | Session-local generation number selected by `sessions.active_view_gen`. |
| `connection_id?` | Connection generation supplying this synchronization. Identifies late input from an old connection. |
| `sync_mode` | Synchronization mode, including ordinary resume or full history replay. |
| `state` | Build state that determines eligibility for activation. |
| `started_seq` | Committed event watermark when the build started. |
| `replay_end_seq?` | Watermark at the full-history completion marker. Ordinary resume need not wait for a marker. |
| `synced_seq?` | Watermark covered by current-state synchronization. |
| `completed_at?` | Time the build outcome was recorded. |

#### `entity_views`

Latest materialized state of one entity in one generation, read directly by session inspection.

| Field | Meaning |
| --- | --- |
| `session_id` | Owning session. |
| `gen` | View generation, referencing `view_generations` together with session ID. |
| `kind` | Entity class such as message, tool call, foreground state or background activity. |
| `entity_key` | Stable key in this class and session. Part of the composite primary key with session, generation and kind. |
| `body` | Current entity content after applying the relevant replace, append or merge rule. |
| `last_seq` | Sequence of the last event applied to this entity version. Retained after event pruning. |
| `last_observed_at` | Time the daemon last observed and updated this entity. |

#### `payloads`

Shared content-addressed payloads. Multiple records can reference the same encoding, media type and bytes.

| Field | Meaning |
| --- | --- |
| `id` | SHA-256 over encoding version, media type and original bytes. |
| `media_type` | Media type used for decoding and included in the digest. |
| `byte_len` | Raw length used for integrity checks and storage placement. |
| `inline_bytes?` | Inline bytes for small payloads. Exactly one of this field and `relative_path` is set. |
| `relative_path?` | Path relative to the daemon's private payload directory. The file must be durable before committing its reference. |
| `created_at` | Database registration time. |

### ACP v1 ordering and dispatch

#### `compat_sessions`

Maps the v1 adapter's platform session to a real v1 backend context.

| Field | Meaning |
| --- | --- |
| `session_id` | Platform session ID, primary key and foreign key to `sessions.id`. Only v1 sessions have a row. |
| `v1_backend_scope` | Backend identity namespace used to verify account, workspace and backend ownership on resume. |
| `v1_session_id?` | Actual v1 session ID. The synthetic v2 ID exposed upstream is stored separately in `sessions.backend_session_id`. |
| `next_ordinal` | Ordinal for the next adapter history entry. Advance it in the insertion transaction. |
| `context_state` | Actual availability or recoverability of the v1 context. Distinguishes readable history from resumable execution. |

#### `compat_history`

Ordered message insertions and entity updates owned by the v1 adapter and available for replay.

| Field | Meaning |
| --- | --- |
| `session_id` | Platform session and input deduplication scope. |
| `ordinal` | Adapter-assigned session-local history position. With session ID it forms the primary key, independent of `events.seq`. |
| `kind` | Entry type, such as user message, agent message or tool update. |
| `entity_id` | Stable adapter-assigned message or entity ID. Multiple updates can refer to one entity. |
| `input_key?` | Input idempotency key locating the original input in retained session history. |
| `input_digest?` | Digest of normalized parameters of keyed input for detecting conflicting reuse. |
| `body` | Actual message or entity-update payload retained by the adapter. |
| `created_at` | Durable history insertion time. |

#### `compat_dispatch`

Tracks physical v1 dispatch for an inserted user message. Each session advances in FIFO order.

| Field | Meaning |
| --- | --- |
| `session_id` | Owning session. Independent session queues can execute concurrently. |
| `input_ordinal` | Ordinal of the user message in `compat_history`. With session ID it forms a primary and foreign key. |
| `state` | Pending, dispatching, finished or unknown. An unknown head blocks later work in this session. |
| `attempt_id?` | Outbound v1 prompt's `rpc_attempts.id`. Empty before claiming dispatch. |
| `started_at?` | Dispatch start time. Consult state separately for evidence of a backend response. |
| `ended_at?` | Time this dispatch was recorded as terminal. Outcome determines its certainty. |
| `stop_reason?` | Actual stop reason reported by v1, such as normal completion or cancellation. Unknown when the connection is lost. |
