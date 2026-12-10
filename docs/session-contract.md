# Shared session contract

An authorized caller can take over a session from another frontend connected to the same daemon and project. The daemon allocates IDs, checks ownership and concurrency preconditions, and commits events. The terminal CLI, built-in `/mcp` and standalone `agentmux mcp` expose these semantics.

## Operation mapping

| Management operation | CLI (after `agentmux`) | MCP tool |
| --- | --- | --- |
| List projects and agents | `project list` | `agentmux_list_projects` |
| Start a Work with a workspace and optional member tree | `work create` | `agentmux_create_work` |
| Inspect or close a Work | `work get`, `work close` | `agentmux_get_work`, `agentmux_close_work` |
| Append or inspect a Work Entry | `entry create`, `entry get` | `agentmux_create_work_entry`, `agentmux_get_work_entry` |
| Open a session | `session create` | `agentmux_create_session` |
| List or inspect sessions | `session list`, `session get` | `agentmux_list_sessions`, `agentmux_get_session` |
| Resume an existing session | `session resume` | `agentmux_resume_session` |
| Submit input or check its receipt | `submission create`, `submission get` | `agentmux_create_session_submission`, `agentmux_get_session_submission` |
| Page or follow events | `session list-events`, `session watch` | `agentmux_list_session_events` with the returned cursor |
| Answer an approval or elicitation | `interaction answer` | `agentmux_answer_interaction` |
| Cancel foreground work or close a session | `session cancel`, `session close` | `agentmux_cancel_session`, `agentmux_close_session` |

MCP hosts discover tools with `tools/list`, invoke them with `tools/call` and read App resources on their current connection. Both MCP entry points share the definitions. The standalone frontend advertises the tools negotiated with the target daemon. Each call is authorized for its caller and project. [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) · [MCP Apps](https://modelcontextprotocol.io/extensions/apps/overview)

**Create and query.** Select an agent or launch profile in an authorized project. The daemon records the creation request and its key before dispatch. Within a scope, identical keys and arguments return the original record. Different arguments under the same key produce a conflict. If the `session/new` acknowledgment is lost and cannot be reconciled uniquely, retain an unknown outcome. Lists, details and events read platform records. Explicit resume reactivates the backend session.

**Handoff.** Session details include `sessionId`, `agentId`, `projectId`, connection state and generation, last observation, foreground state, known background work, pending interactions, control version, `viewGeneration` and snapshot cursor. Approvals have their own `interactionId`. IDs and cursors belong to the target daemon. A host can switch between stdio and the daemon's `/mcp` using the same IDs. Discover sessions again when changing to a different daemon.

## Management connections and version negotiation

Management CLI and standalone MCP can use the local Unix socket, plain HTTP or HTTPS. Each network listener also exposes `/mcp`. To pair a new device, the owner issues a credential over the daemon's local socket. The new device binds it to the chosen target, and the owner can revoke it individually. [Pair a new device](cli.md#pair-a-new-device)

**Check the response header first.** A client carries its supported daemon release versions. The current implementation calls the read-only `GET /api/v1/server-info` on first access. Every management response, including errors, empty responses and an SSE stream opening, carries `AgentMux-Server-Version`. The generated Rust SDK validates it before decoding a result or fault. Standalone MCP advertises tools supported by both sides.

**Check write preconditions.** The client sends `AgentMux-Expected-Server-Version`. The daemon checks it before registering a submission, writing the database or contacting an agent. If the version changed, return `412 Precondition Failed` with the actual version and renegotiate. If a write has already been sent and its response is unrecognizable, its outcome remains unknown until reconciled by the original request key or ID.

## Registration, acceptance and execution

| Stage | Evidence | Caller behavior |
| --- | --- | --- |
| **Registered** | The daemon has persisted `submissionId`, session, request key and content digest. | The caller may disconnect and query later. Downstream dispatch may still be pending. |
| **Accepted** | Successful v2 `session/prompt` returns the `messageId` inserted into the conversation. | Associate the submission with the user message. Later model or tool failures preserve the acceptance record. |
| **Execution updated** | `session/update` can contain a message, tool, foreground state, background entity or stop reason. | Update that session and entity. Updates may arrive before the prompt receipt, so their order alone cannot establish acceptance. |

Submission state distinguishes pending, sent awaiting acknowledgment, accepted, rejected and unknown. Session foreground state is `idle`, `running`, `requires_action` or `unknown`. An idle foreground can coexist with background work. An input need not produce a single final report. Use the agent's reported state to decide whether an approval blocks the foreground. [ACP v2 prompt lifecycle](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle)

**Retries.** For v2, persist and forward the input's `idempotencyKey`. Within the session and the backend's message/key retention period, identical input and key can recover the original message ID. To send the same text intentionally twice, use two keys. If the message was discarded, the session was lost or v1 disconnected after dispatch, local registration alone cannot establish the downstream outcome. Preserve the submission and its latest evidence for reconciliation. [ACP retry and retention](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle#retrying-a-prompt)

## Work members and first input

A Work has its own ID and may contain multiple Agent tree members. Each member has an independent session. The tree directory supplies the member IDs, responsibilities and session IDs. A Work Entry selects members by ID or defaults to the current roots. Every delivery refers to its own session submission. The Work and its member sessions have separate lifecycles. [Work operations](architecture.md#work-results-and-closure)

**Single-agent shortcut.** The daemon commits the Work, the member session in `opening`, its open operation and the first input's submission in one transaction. For a managed workspace the Work is committed first as a reservation, and the other three follow in one transaction once the checkout is bound. The request key owns the Work within its Project and the first input within the member session. A retry returns the stored Work before any directory check, so it cannot register a second submission.

A connected member can register a message through its scoped MCP tools. The daemon verifies its identity and the recipient's live membership in the same Work inside the admission transaction. Message retries use a key scoped by Work and authenticated sender. Each message has one addressed delivery through the existing session submission flow. Explicit Work closure and member retirement apply the same cancellation rules to unclaimed message deliveries. [Member messaging](architecture.md#member-discovery-and-messaging)

**Dispatch.** When the member session becomes active, the daemon dispatches the registered input through the same path as `submission create`. A v2 backend receives `session/prompt` with the Work's request key as `idempotencyKey`. A v1 session adds the input to its ordered queue in the transaction that activates it. Before either happens, the daemon checks the content against the connected backend's protocol version and prompt capabilities, as `submission create` does before it registers. The submission then moves through the stages above. The Work snapshot repeats its status, `messageId` and reason as `initialInput`.

| Condition | Outcome of the first input |
| --- | --- |
| The member session fails to open | `cancelled_before_send`. The open operation carries the reason. |
| The connected backend cannot take the content, such as an image for an agent without image support | `rejected` with the reason. The agent receives nothing, and the member session stays active for input that it supports. |
| The Work is closed before a backend claims the input | `cancelled_before_send`. An input that a backend already claimed keeps its own outcome. |
| The daemon restarts before the open was dispatched | Recovery dispatches the open, and the input follows when the session becomes active. |
| The daemon restarts after the session was active and before the input was dispatched | The input stays registered. `session resume` dispatches it. |
| The backend exits after the prompt was written | `unknown`, as for any submission. |
| A managed workspace does not become ready | No member session and no submission exist. `initialInput` reports `cancelled_before_send` with the reason. |

**Workspace on open and resume.** The member's launch carries a grant for its Work. Opening and resuming check it against the stored binding and start the backend in the recorded directory. A directory that is missing, moved, replaced or already reclaimed makes the open or resume fail with the reason. No other directory is used.

**Backend release.** The daemon records a member's launch before it starts the backend process, at open and at every resume. It records the release once it has observed every process of that launch exit. It observes the exit when the launch fails before connecting, after the connection ends, after `session close` and during a graceful daemon stop. A daemon that was killed has made no such observation for the processes it left behind, including one that had not answered `initialize` yet. That gap stays on the Work's record. A later resume and its observed exit do not close it. Managed workspace cleanup depends on this record. [Workspace cleanup](architecture.md#work-workspace)

**Closing the Work.** Closing ends intake for the Work. The member session, its pending approvals and its claimed submissions stay under this contract. Close the session itself to stop its backend.

## Reverse requests and concurrent control

**Answer on the original connection.** The agent requests permission via `session/request_permission` or prompts for input via negotiated `elicitation/create`. Persist the request, options or input schema, session and connection generation. Both frontends can read the same pending item. Before answering, validate project authorization, ownership, options and liveness of the original connection. Atomically choose the first valid answer, then deliver it.

If CLI and MCP answer concurrently, the later caller sees the existing disposition or a conflict. A disconnect after selection leaves the answer selected with delivery unknown. After reconnecting, the agent must reissue or resolve outstanding requests. Reuse of an RPC ID on another connection cannot authorize delivery of the old answer.

On `$/cancel_request`, identify the pending request by its original connection and request ID. Mark it withdrawn, respond `cancelled` on that connection, and remove it from pending lists. Late answers report withdrawal. Serialize selection and withdrawal so the original request receives at most one response. [ACP request withdrawal](https://github.com/agentclientprotocol/agent-client-protocol/blob/50672b4ce6563a90dd0e4a82a2d3a398dc1181ee/docs/protocol/v2/cancellation.mdx)

| User action | Effect | When to report success |
| --- | --- | --- |
| Stop `watch` or close chat | Ends this client's observation. Other clients, the daemon and the agent can continue. | When local observation ends. |
| `cancel` | Requests a stop of foreground work, including input already received but still awaiting insertion. Inserted history and listed background work remain. | After the write report “Cancellation sent.” Report “Foreground work cancelled” only on the matching `idle` update with `stopReason=cancelled`. |
| `close` | Releases the live session and stops associated background work and children according to the protocol. Unrelated sessions may share the same agent process. | Confirm when the backend completes closure. Stored history remains readable. |

Cancel and close carry the observed connection generation and control version. A changed target produces a conflict. ACP v2 `session/cancel` is a one-way notification with no request ID or direct receipt. If work finishes naturally, show its actual reason. An unqualified `idle` means foreground stopped with unknown cause. An already idle agent may emit no update. Preserve uncertainty on an ambiguous write or disconnect. Reconnecting never repeats the cancellation against a new turn. [Foreground cancellation](https://github.com/agentclientprotocol/agent-client-protocol/blob/50672b4ce6563a90dd0e4a82a2d3a398dc1181ee/docs/protocol/v2/prompt-lifecycle.mdx#cancellation) · [Session closure](https://agentclientprotocol.com/protocol/v2/session-setup)

## Snapshots, cursors and recovery

**Reopening a client.** Read details, `viewGeneration` and `seq` from the same SQLite snapshot, then fetch committed events strictly after `seq`. Each page returns the next cursor. Events carry project, agent, session, source, receipt time and live/replay origin. A host or standalone MCP process can restart and resume through the daemon. An expired cursor requires a fresh snapshot.

**Reconnecting the backend.** Load management records, invalidate the old connection, initialize and attempt `session/resume`. Normal resume synchronizes current state. For history recovery request `replayFrom` and build a staging view. Switch generations only after `replay_complete`, state synchronization and successful resume. An interrupted replay preserves the original view and observation time. Replayed messages and usage do not trigger live notifications or double counting. [ACP resume](https://agentclientprotocol.com/protocol/v2/session-setup)

**After replay, replace the snapshot.** The daemon records `view_replaced` in the same transaction that switches the active generation. On that SSE event, `session watch` refreshes via `session get`. A paged MCP consumer calls `agentmux_get_session` after seeing it in `agentmux_list_session_events`. Replace the whole view and continue at the new snapshot's own cursor. A failed refresh remains pending. This also covers readers who opened the old view midway through replay.

| Condition | Response and next action |
| --- | --- |
| Selected daemon unreachable | Report failure for that target. Reconcile its requests and cursors after it returns, even if another daemon is running locally. |
| Host disconnects from `agentmux mcp` | The selected daemon retains registered sessions. Reconnect the host or use the CLI or built-in `/mcp` with the same IDs. |
| Write sent, receipt lost | Query by original request key or submission ID. Preserve unknown status and last observation time until new evidence arrives. |
| Native context lost, or only v1 adapter history survives | History remains readable. Report the original context as unrestorable. Starting a new session requires an explicit caller request. |
| Permission, capability or control version mismatch | Return the reason, associated ID and available actions. Refresh stale state before deciding. |

See [delivery and acceptance](delivery.md) for end-to-end verification.
