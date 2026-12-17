## Context

[Work workspace contract](../../../docs/architecture.md#work-workspace), [request examples](../../../docs/api-map.md#work-and-input), and [CLI examples](../../../docs/cli.md#use-an-existing-directory-for-a-work) describe the accepted directory behavior. The current code launches sessions from the registered Project root. Work and Session have separate identities. A Work in this increment starts one member and records its eventual Session.

## Goals / Non-Goals

- Deliver real Work creation and follow-up observation on the three management surfaces.
- Bind an existing directory safely, or opt into a daemon-managed independent Git checkout.
- Preserve existing session behavior and operation evidence. Keep tree management, events, result publication, UI, and the broader SDK refactor outside this increment.

## Decisions

- Use `POST /api/works`, `GET /api/works/{workId}`, and `POST /api/works/{workId}/close` for the Work resource, as in the latest reviewed design. The same management operations support `agentmux work create`, `agentmux work get`, `agentmux work close`, and MCP tools `agentmux_create_work`, `agentmux_get_work`, and `agentmux_close_work`. Use the existing transport authentication and version checks. An idempotency key owns Work creation and any initial input. Report durable registration and actual downstream acceptance separately.
- Reuse the current typed project and launch checks. Store the canonical existing directory with the Work before dispatch and use it for the member Session and its recovery. A local Unix-socket CLI call resolves `--cwd .` at invocation. HTTP(S) and MCP accept paths absolute on the daemon host. If no mode is selected, use a configured Project default or the existing Project root.
- Make managed provisioning available only for Projects that explicitly configure a managed root. Use native Git worktrees for this increment, with a fixed argument vector and a durable Work-specific reservation. Prepare the checkout on the daemon, authorize the resulting canonical directory, and attach the ownership record to that Work. Use a separate workspace module for filesystem operations and keep those operations outside SQLite transactions. A retry must reuse the binding or expose the uncertain/failure state.
- Work closure ends further intake for that Work. Preserve in-flight session and approval evidence. Record every managed launch before the process starts and retain the directory if any launch lacks exit evidence. After retention, the provider can remove a verified Work-owned checkout with no modified, untracked or ignored files. A dirty, unverified, or still-in-use checkout stays available with an observable reason. Existing workspaces remain under user ownership.

## Risks / Trade-offs

- An existing checkout is shared state by choice. Its uncommitted files can be observed or updated by other processes using it, within the selected Project permissions.
- A Work-controlled directory must stay inside its authorized root after canonicalization. Recheck before launch, resume, and cleanup. A changed or missing directory is reported rather than replaced implicitly.
- Provisioning and filesystem cleanup can fail midway. Persist enough evidence to recover or surface a conflict without deleting unrelated files or dispatching again blindly.
