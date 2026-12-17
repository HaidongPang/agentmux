## Why

A caller working in an existing checkout needs to open a Work in that same directory and share its current files with the selected Agent. Automated parallel jobs also need an optional daemon-managed checkout. The session baseline already validates a Project's launch directory. The approved Work workspace design now needs a working entry point.

## What Changes

- Start and inspect a durable single-member Work through CLI, REST, and MCP.
- Bind an existing directory or provision an optional managed checkout on the daemon host.
- Run the first input through the existing persistent session and delivery flow.
- Close a Work without discarding user-owned files and safely reclaim a clean managed checkout once available for cleanup.

## Capabilities

### New Capabilities

- `work-workspaces`: Work creation, pinned working directories, and ownership-aware cleanup.

### Modified Capabilities

## Impact

This change adds a Work resource, a SQLite migration, a workspace option for the launcher, and commands and tools. It reuses the Axum and rmcp management adapters and existing ACP session lifecycle. Multi-member tree edits, event intake, Work result publication, the general OpenAPI/SDK rollout, and new App views remain separate changes.
