# Delivery and acceptance

Each platform ships one `agentmux` executable. Machine A runs `agentmux daemon` and owns the agents and sessions. Machine B can run management commands, serve MCP over stdio or expose HTTP MCP. The design and its acceptance conditions are separate from the recorded outcomes below.

## Cross-machine handoff

1. Start the daemon on A with its Unix socket and HTTPS listener. A chat host connects directly to A's `/mcp` and opens two independent review sessions.
2. Close the chat. On B, run `agentmux --host "$DAEMON" session list`, where `DAEMON` is A's HTTPS base URL. Answer an approval in the first session.
3. Have the host start `agentmux --host "$DAEMON" mcp` over stdio on B. Use the original session ID to read the approval and new output. The other review retains its own messages, approvals and state.
4. Reverse the handoff. Open a session in the CLI and take it over in an ordinary MCP client. The caller decides how to combine the reviews.

## Verified implementation

The November 23, 2026 baseline passed **12 binary acceptance scenarios and 7 storage/migration tests** on macOS ARM64 and Debian 12 ARM64. Linux used Rust 1.90 and a release build. macOS also passed `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`. Run `cargo test --locked --workspace` to repeat the automated suite. It uses isolated home directories, temporary certificates and separate ACP fixture processes. Current checks for the generated REST SDK appear under [Work collaboration and OpenAPI](#work-collaboration-and-openapi).

The binary acceptance tests require Git and OpenSSL 3 or later on `PATH`.

| Area | Exercise | Evidence |
| --- | --- | --- |
| Management and storage | Instance lock, stable IDs, profile revisions and retirement, concurrent idempotency, corrupted payloads, unknown/newer databases and an interrupted initialization. | Schema v1. The implemented migration covers empty database to v1. |
| Five MCP configurations | Built-in HTTP MCP plus each combination of socket/HTTP upstream and stdio/HTTP downstream. Submit the same key through all five. | All advertised 12 tools, served the same App resource and returned the same submission ID. |
| Sessions, cancellation and replay | Natural completion racing cancel, concurrent approvals and withdrawal, login elicitations, controlled child sessions, generation switch, SSE disconnect, v1 head loss and daemon termination. | v1/v2 fixtures controlled timing. Database and management responses agreed. Terminal observation resumed after a brief daemon outage. Ctrl+C ended only the watcher. |
| HTTP and authorization | Concurrent socket, HTTP and HTTPS access. A TLS OIDC test issuer served discovery and JWKS with Ed25519 signatures. | Checked signature, expiry, issuer, audience, single owner, server headers on errors and write preconditions. |
| Third-party ACP backends | Codex ACP 2.7.1-preview.3 (v2) and Claude Agent ACP 0.108.1 (v2 and v1) exercised open, input and close. | Native v2 returned a message ID. Codex also exercised unauthenticated refusal. Positive runs used an empty project and isolated credentials to verify protocol delivery. |
| MCP App | Chromium loaded the card in the official Basic Host 2.1.0, refreshed sessions, sent text, selected a permission option and submitted a structured form. | Observed original text, selected option and structured fields at the downstream ACP peer. The host coverage is the [official Basic Host](https://github.com/modelcontextprotocol/ext-apps/tree/6cc763a8291b1fbbca8e3844efbcea1b9162b5a5/examples/basic-host). |

### Two-machine record

A and B were separate Debian ARM64 virtual machines on one physical host. Each had a distinct verified kernel boot ID and its own data directory. A ran the daemon and ACP fixture. Starting from an empty configuration, B imported its credential from stdin into its local Secret Service. The VMs connected over private TCP.

| Exercise | Observed result |
| --- | --- |
| B opened and sent from the CLI, then retried the same key through A's built-in MCP and B's HTTP MCP. | All three returned the same submission ID. A's ACP process received the prompt once. |
| A second session started through MCP and continued running while the first requested permission. | B answered through HTTPS management and read the write-back event through stdio MCP with HTTPS upstream. The second session continued. |
| Credentials were interchanged between endpoints, then A revoked B's device individually. | Each endpoint rejected the wrong credential. B's next request failed after revocation. B had no management database. |

The request key was `once`. The main session was `85d762fa-4b29-4639-a009-d3dd61f7e1e4`, the independent session `7565c1a2-4a72-4178-818a-776cf5875cf2`, the submission `c1c477cf-4b2b-4f09-a61a-4c528464dfbf`, and the interaction `c785341d-4fee-41b5-b35d-fcfa54d6bdd6`. The last observed main-session watermark was `26`.

## Work workspace slice

The December 4, 2026 change adds Works with one member in an existing or a managed workspace. The earlier two-machine record covers the session baseline.

**Where the checks ran.** macOS 27.0.1 on ARM64 with Rust 1.90.0, Git 2.54.0 and Python 3.9.6. The suite started the compiled daemon on a Unix socket and loopback HTTP and HTTPS listeners. The v1 and v2 ACP fixtures ran as subprocesses. Repositories, checkouts and database files used temporary directories.

| Check | Transport | Observed outcome |
| --- | --- | --- |
| `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` | None | Both passed. |
| `cargo test --locked --workspace` | Unix socket, loopback HTTP and HTTPS, and stdio | All 29 Rust tests and all 19 binary acceptance scenarios passed. Seven of the binary scenarios exercise Works. |
| Existing checkout | Shared management dispatch as the local owner | A checkout with an uncommitted file became the `cwd` of the agent process and of `session/new`. The agent received the text once, with the request key as `idempotencyKey`. A v1 agent received it once through its queue. An image as the first input was rejected for a v2 and a v1 agent without image support. Neither received it, and both then took a text follow-up. An identical retry returned the same Work. Other arguments under the key conflicted. Relative, missing and non-directory paths were invalid. A path outside the Project, a symlink leading out, a `..` escape and a path inside a managed root were forbidden. No refused request started an agent. Closing kept the file and the session. |
| REST | The daemon's management router over an in-process byte stream, once as the local-socket listener and once as a network listener with a paired device token | `POST /api/works`, `GET /api/works/{workId}` and `POST /api/works/{workId}/close` returned the shared snapshot. A write without the expected version returned `428` and a stale one `412`. A missing or wrong token returned `401`. `/api/v1/works/{workId}` returned `404`. Session routes under `/api/v1` and a direct session's Project-root `cwd` were unchanged. The closing device was recorded. |
| MCP | The daemon's MCP server over an in-process line-delimited stream as `mcp_owner` | `tools/list` returned 15 tools. The MCP tools for Work creation, retrieval and closure returned the same snapshot as the dispatch, started a managed Work once and removed its checkout after the member session closed. |
| Managed checkouts | Shared management dispatch | Two Works received separate Git worktrees and sessions from the same base commit, without the Project's uncommitted file. Cleanup reported `pending` while the backend ran, then removed the clean checkout and its untouched branch. An untracked file, a modified file and an unreferenced detached commit kept the checkout as `dirty`. A file ignored through a tracked `.gitignore` kept it as `dirty` too, listed as `!! output.log`, and the checkout was removed without force once that file was gone. A launch whose process exited before `initialize` was seen to exit, and its clean checkout was removed. A replaced directory, a symlink at the path, a missing directory and a changed managed root kept it as `replaced`, `missing` and `foreign`. A commit on the Work's branch survived the removal. A retention of one hour kept a clean checkout `pending`. A Project root that is no Git repository refused the request with nothing recorded. A provisioning failure after the reservation stayed on the Work, and its retry started no agent. |
| Restart and recovery | Three daemon lifetimes on one data directory | After a graceful stop, both Works kept their workspace, session and first input. A retry created nothing and each resume used the stored `cwd`. After a stop without exit records, the managed checkout stayed `blocked` as `unverified`. Resuming the member, closing it and a further graceful restart left that decision and the checkout unchanged. A daemon lost while an agent had started in its checkout and not yet answered `initialize` left the same record, and neither the periodic pass nor an explicit close removed that checkout. A Work recorded before its open was dispatched was launched by recovery and received its input once. An input registered for an already active member was delivered by `session resume`. |
| Storage | SQLite in a temporary directory | Schema v2. A version 1 database migrated in place and kept its instance and Project records, and the Project received the default workspace policy. A version 2 database without its Work table was refused. Work, member session, open operation and first input committed together. Closing cancelled only unclaimed deliveries. |
| Configuration | The built `agentmux daemon` reading the acceptance suite's `daemon.toml` | The daemon served two Projects from a schema v2 database. One Project configured `[projects.workspace]` for the managed checkout scenarios. In a unit test the configuration reader resolved the managed root and rejected each invalid `workspace` setting. |

**Binary acceptance.** The local CLI used `--cwd .` against an existing checkout with uncommitted files. A paired client used a daemon-host absolute path over HTTP and HTTPS. The Work operations passed through the native MCP endpoint and the stdio relay. After a crash before `initialize` returned, the test observed the original process alive and the checkout retained as `blocked / unverified`. A checkout containing only an ignored file stayed `blocked / dirty` until that file was removed.

## Agent tree and event subscriptions

On December 7, 2026 the locked suite passed 30 Rust tests and 22 binary acceptance scenarios on ARM64 macOS. The daemon used a Unix socket and loopback HTTP and HTTPS. ACP v1 and v2 fixtures ran as subprocesses. Formatting, Clippy and OpenSpec validation passed.

| Check | Observed outcome |
| --- | --- |
| Tree lifecycle | Created from matrix and adjacency forms. A stale revision and a cycle failed. Reparenting and replacement retained the selected member and session IDs. Reading with a current ETag returned 304. Removing a branch kept its prior delivery and session history. |
| Addressed input | The first Entry reached two roots. A subsequent Entry targeted a v1 member by its instance ID. A retired or foreign member was refused. |
| Event correlation | Concurrent events for one subject reached the same active Work with separate Entries. Replaying an event retained its Work and Entry across restart. A follow-up reused its tree even while the TreeSpec file was invalid. A new subject reported a failure, and a distinct event after closure created a new Work. |
| Event recovery | A SQLite test reopened the store after event admission and again after Work and Entry registration. The pending disposition kept the pinned Work and recovered the same Entry. |
| Managed cleanup | Retiring a still-running member left its managed checkout pending. Closing the retired member's session allowed cleanup to remove the verified clean checkout. |
| SQLite upgrade | Built the previous binary and created an actual schema v2 Work in a temporary daemon. The schema v3 daemon preserved the Work, bound directory, member session, first message and creation request key. |

## Work collaboration and OpenAPI

On December 7, 2026, 24 binary acceptance scenarios passed on ARM64 macOS with ACP v1 and v2 fixture subprocesses. Check the behaviors below with the locked workspace suite. The SDK artifact check uses `tooling/generate-sdk.sh --check`.

| Check | Observed outcome |
| --- | --- |
| From event to conclusion | A normalized ticket event created the Work. A v2 member discovered a later v1 member and exchanged two messages through the injected stdio MCP relay. The designated member published the result. A follow-up after restart reused the same Work and the owner revised and closed it. |
| Scope and retries | A member could read its own inbox. A foreign Work, another member's inbox and an unprivileged result write were rejected. Retiring a member invalidated its grant while its backend process remained live. Message and result retries retained their recorded IDs or receipts. |
| Restart and migration | The two messages and result were readable after a daemon restart. A schema 3 daemon created a Work in a temporary database. Schema 4 preserved the workspace, member session, Entry and first message, and successfully published a result against that migrated Entry. |
| Contract and transport | The generated Rust SDK created a Work over the Unix socket and published a result over HTTP. The HTTP and HTTPS listeners served the same bytes as the checked-in OpenAPI document. Regeneration matched both checked-in artifacts. |

## Layer boundaries and MCP Apps

The December 7, 2026 refactor passed the locked workspace suite on ARM64 macOS with ACP v1 and v2 fixtures. The REST exporter and generated SDK matched their existing artifacts. The binary acceptance suite fetched the Work and session App resources through the built-in endpoint and standalone relays.

A sandboxed Chromium test host loaded the two generated HTML resources. The Work view rendered members, the latest delivery receipt and the conclusion, then refreshed to the closed state. The session view displayed a transcript, answered a permission request and sent a follow-up. Both App bundles reproduced from the locked TypeScript project. Commercial MCP hosts have their own integration checks.

### Workspace crate split

On December 7, 2026, the integrated workspace passed 31 Rust tests and 24 binary acceptance scenarios on ARM64 macOS 27.0.1 with Rust 1.90.0. The daemon used ACP v1 and v2 fixture subprocesses. The suite covered Unix socket and loopback HTTP(S) management, CLI watch across a daemon restart, and built-in HTTP and relayed stdio or HTTP MCP. Cargo metadata confirmed the client and server dependency boundaries. OpenAPI and SDK regeneration and the embedded MCP App build check passed.

## Management operation naming

On December 7, 2026, the renamed contract passed 31 Rust tests and 24 binary acceptance scenarios on ARM64 macOS 27.0.1 with Rust 1.90.0 and ACP v1 and v2 fixture processes. The generated SDK called `CreateWork`, `GetWork` and `ListWorks` over the Unix socket and loopback HTTP. The live OpenAPI document matched the generated artifact over HTTP and HTTPS. CLI and MCP acceptance used the renamed operations, and the embedded App build and consistency check passed. The OpenAPI and SDK generation check, formatting, Clippy and strict OpenSpec validation passed.

## REST API reference

On December 8, 2026, the document acceptance test on ARM64 macOS 27.0.1 with Rust 1.90.0 fetched the OpenAPI JSON, Redoc page and embedded script over HTTP, HTTPS and the Unix socket. It verified the status, content type, server version and body on each listener. A daemon with only the Unix socket enabled returned all three resources to curl. Chromium 159 rendered the API reference and its footer badge on loopback HTTP while all requests to other origins were blocked.

The December 8 resource navigation check on the same platform verified one resource tag per operation and included every declared tag in a Redoc sidebar group. The HTTP, HTTPS and Unix socket reference matched the generated OpenAPI artifact. The SDK regeneration check and Clippy passed.

## Source-only builds

On December 10, 2026, the public source tree regenerated its web assets and passed 31 Rust tests and 24 binary acceptance scenarios with ACP v1 and v2 fixtures on ARM64 macOS 27.0.1 and Rust 1.90.0. The tests exercised Unix socket and loopback HTTP(S) management. The SDK, Clippy, App bundle and release workflow syntax checks passed.

## Implementation sequence

| Stage | Scope | Exit evidence |
| --- | --- | --- |
| Protocol baseline | Pin the ACP v2 draft schema, MCP revision, SDK, v1/v2 agent versions and permission profile. | Capture actual stdio initialize, open, input, update and cancellation frames with the backend identity. |
| Local sessions | Connect the CLI, daemon socket, session service, launcher, v2 backend, SQLite and default stdio MCP. | Discover, open, send, inspect, follow up, answer, cancel and close from a terminal and an ordinary MCP host. |
| Network and MCP | Add HTTP(S), the daemon's `/mcp`, `--host` and `mcp --listen`. | Direct and relayed two-machine calls enforce the same authorization and read the same App resource. |
| Recovery and v1 | Introduce cursors, connection generations and durable v1 insertion, ordering, idempotency and dispatch. | Check original message IDs, per-session FIFO, queued cancellation, restart history and backend context availability. |
| Concurrent clients and failures | Run separate sessions and callers and interrupt watcher, ACP and daemon independently. | Compare IDs, dispositions, cursors and backend evidence. Check card actions against permissions and tool results. |

## Acceptance matrix

| Scenario | Exercise and passing outcome |
| --- | --- |
| Distribution and external upgrades | Install one executable on A and B. Update each independently. The client negotiates with A, while daemon restart recognizes the existing database and retains sessions and configuration. |
| Migration | Try empty, current, supported older, newer and unknown databases. Interrupt before commit. A successful migration updates schema, data and version together. Failure preserves the last committed state. An unsupported database prevents serving or dispatch. |
| Terminal-only operation | Discover, open, send, read, inspect delivery, answer and close using the CLI. Human output supports each step and script output is JSON or JSON Lines. |
| Concurrent listeners | Keep a Unix socket, HTTP and HTTPS active on A. Both network listeners serve `/mcp`. B's session runs in A's project directory. |
| Direct and bridged MCP | Exercise direct daemon HTTP MCP and all four upstream/downstream combinations. Read tools and App resources through each. Stdio stdout carries only MCP. Stopping a bridge preserves the session and direct access. |
| Handoff and observation | Open through MCP, answer and follow up in CLI, then reverse. IDs, messages, decisions and cursors match. Ctrl+C or closing chat ends that observation. |
| Parallel independent sessions | Submit the same text to two sessions. Follow up or cancel only A. B receives neither A's input nor its cancellation. |
| Acceptance and execution | Deliver an update before the prompt receipt and a tool error after insertion. The client preserves the receipt and associates subsequent evidence with the correct session. |
| Idempotency and crashes | Retry the same key, change arguments under the same key, and lose the response after v1 dispatch. Return the original record or a conflict as appropriate. Preserve an unverifiable result as unknown. |
| Racing answers and controls | Answer simultaneously, withdraw a pending approval and cancel using a stale control version. Select at most one answer and reject stale writes. |
| Foreground cancellation | Exercise cancellation, natural completion, disconnect after notification and an already idle session. Report cancellation sent on write. Confirm a cancelled foreground only from the corresponding `idle` and `cancelled` evidence. |
| Mid-replay handoff | Open the old snapshot during replay. Read the switch event through SSE and MCP, including a disconnect during refresh. Resume from the new snapshot's cursor. Each recovered and subsequent live message appears once. |
| Recovery | Disconnect a slow reader, expire a cursor, interrupt a replay and lose backend context after restart. Resume or resnapshot explicitly. A failed replay preserves existing views and counters. |
| Permissions | Try the same restricted request through CLI and both MCP entry points, including a backend unable to enforce the profile. A socket upstream preserves the remote caller's project restrictions. |
| Target unavailable | Disconnect B from A while a different local daemon is running on B. Both CLI and MCP report failure for A. Once A recovers, resume with the original session ID and cursor. |
| Work in an existing checkout | Run `agentmux work create --cwd .` over the local socket in a checkout with uncommitted changes. Select an absolute daemon path over HTTP(S) and MCP. The agent process and ACP session use that directory and receive the input once. A relative path and a path that leaves the Project are refused before an agent starts. |
| Work retry and restart | Retry with the same key, change arguments under that key, then stop the daemon gracefully and by a kill. One Work and one delivery exist. `work get` and `session resume` use the stored binding. |
| Managed workspaces | Start two managed Works in one configured Git Project. Each receives its own checkout and session. An unavailable provider or directory is reported and no agent starts in another directory. |
| Work closure and cleanup | Close an existing-directory Work and keep its files. Close managed Works whose checkout is active, dirty, replaced, foreign and clean, one that holds only an ignored file, and one whose daemon was killed while its agent was starting. Only the verified clean checkout whose every backend process was seen to exit is removed. Every other state is reported with its reason. |

Record backend and protocol versions, entry point, project/session IDs, request key or interaction ID, cursor, observed outcome and untested cases. Keep fixture results distinct from real host and backend integration.

## Deployment verification still needed

- **Cloud model execution.** Third-party adapter tests cover ACP negotiation and input delivery. Each deployment must verify its accounts, actual model output and real workspace changes.
- **Hosts and platforms.** The recorded browser host is Basic Host. The recorded platforms are ARM64 macOS and Debian GNU/Linux. Commercial hosts, production authorization services and other architectures need their own evidence.
- **Permission profiles.** The current launcher advertises profiles it can enforce. A project requiring a read-only workspace is shown as unavailable and refused before launch.
- **Work deployments.** The Work suite ran on one macOS host. A Linux run and a two-machine `work create` with a daemon-host path remain to be exercised.
- **Real backends in Work workspaces.** Only the ACP fixture has run in an existing or a managed workspace. Each deployment must verify its backends, Git version, repository size and any submodules.
