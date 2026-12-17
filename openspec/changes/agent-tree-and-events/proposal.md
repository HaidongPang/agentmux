## Why

A Work can bind a workspace and run a single configured agent. Callers need to build and manage a multi-member tree in that same Work. Projects also need to turn a normalized event, such as the first review request or a follow-up for the same PR, into durable input without an external dispatcher.

## What Changes

- Create a Work with an inline tree or a locally expanded TreeSpec. Preserve the single-agent entry point and every stored session.
- Manage the tree, nodes, and subtrees through the shared REST, CLI, and MCP contract. Keep member identity independent of ancestry and session state.
- Record addressed Work inputs with one observed delivery per recipient. Reuse the session delivery path.
- Ingest normalized project events, match daemon-configured subscriptions, and trace each disposition to a Work and its input. Reuse the active Work for the same configured correlation key.

## Capabilities

- `agent-tree-and-events`: Work trees, addressed input, and project event subscriptions.

## Impact

The daemon owns topology, intake, and recovery. An event source adapter calls the same normalized event operation as an ordinary client. This change leaves provider-specific webhook parsing, workflow execution, member-facing credentials, and new MCP App views to separate changes.
