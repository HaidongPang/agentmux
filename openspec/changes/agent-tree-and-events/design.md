## Context

The source already implements a single-member Work with a durable workspace, ACP sessions, and safe Git cleanup. The tree contract in `docs/agent-tree-api.md` defines the public structure and operations. The subscription concept is in `docs/api-map.md`. A node has a stable member ID and references a configured agent in its project.

## Decisions

- Normalize a TreeSpec adjacency list or matrix to parent links using its declared roots. Multiple top-level branches share the Work as a virtual root. The same validator handles inline claims and files. Store effective topology and allocated identities. A TreeSpec stays a file input, and the daemon does not store its path or name as provenance of a Work.
- Use `POST /api/works` for the existing and multi-member launch paths. Accept one configured agent, a tree, or an empty Work. Use the documented tree, node, and subtree routes and their validators. Owner CLI and MCP share typed actions. Stable member IDs and bound sessions survive branch moves.
- Keep a monotonic tree revision and idempotent mutation receipts under the Work. Validate the complete change before storing it or launching agents. Retire removed members and cancel their unclaimed Work deliveries while preserving history. A Work can be closed with its tree still readable.
- Give each Work one workspace binding and each launched member its own ACP session. Do not mistake a session child reported by ACP for a tree member. Preserve backend usage evidence for each member, including retired members, so open or uncertain use still prevents managed cleanup. Migrate v2 data automatically.
- A Work input is a durable entry with one delivery per recipient. A caller can supply explicit member IDs. An omitted recipient list selects the current top-level members. Resolve and validate all recipients in the admission transaction. Recover registered deliveries via the existing session queue and keep accepted, rejected, and uncertain outcomes observable.
- The daemon reads subscriptions from its configuration. Match a normalized event's source and type. Form a correlation key from the configured pattern and the event subject. A matching subscription either finds an active Work or creates a Work from its TreeSpec and appends the event as a Work entry. Keep the selected IDs and decisions for inspection. Orchestration and provider-specific validation belong to callers and adapters.
- Reserve the correlation and store the Work and input linkage without allowing a competing delivery to fork an active Work. Use stable keys for recovery and commit boundaries that make outcomes resumable. Closed Works remain in history, and a new event for that key may create another Work. Event retries return the original disposition, including after restart.

## Risks

- Provisioning may fail or be interrupted before some members can start. Record that outcome without creating another directory or silently retrying process effects.
- A tree mutation can race a Work close or the admission of input. Enforce revision, active-member checks, and intake state in the store transaction.
- A lost backend reply is uncertain. Event acceptance reports a durable receipt and delivery evidence. It cannot establish completion of the model's task.
