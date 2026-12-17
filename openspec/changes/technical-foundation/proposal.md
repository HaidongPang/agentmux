# AgentMux technical foundation

## Why

A user can submit the same input from a terminal, the daemon's `/mcp` or a standalone MCP frontend on another machine. All three need the same authorization, delivery semantics and persistent records so another client can take over the session after a disconnect.

## What Changes

- Ship one `agentmux` executable per platform. The daemon and standalone MCP frontend share tool and App definitions across HTTP and stdio.
- Use Axum for management REST and utoipa with utoipa-axum to generate OpenAPI from registered resources. Generate the Rust SDK used by the standalone client from that document. The [three-layer class diagram](../../../docs/architecture.md#layered-class-diagram) defines the client, daemon and agent contracts.
- Negotiate native ACP v2 or stateful v1. Define insertion, asynchronous execution, concurrent approvals, cancellation, process exit and session recovery.
- Define the management database entities, keys, indexes, transaction boundaries and retention. Users update the binary with their own tools. The daemon identifies and migrates its local `agentmux.db` on startup.
- Verify lost receipts, duplicate delivery and remote caller permissions against identified upstream versions.

## Capabilities

### New Capabilities

- `mcp-access` exposes the same tools and App resources from either process, for a local or remote caller within its permission scope.
- `agent-sessions` opens and resumes sessions using the negotiated protocol. Input records track insertion. Cancellation records the notification write and the agent's reported foreground outcome separately.
- `session-observation` supports cursor-based events, snapshot refresh after replay and handoff of a pending interaction.

### Modified Capabilities

This change introduced the project's initial OpenSpec capabilities. See the [architecture](../../../docs/architecture.md) and [session contract](../../../docs/session-contract.md) for the behavior they cover.

## Impact

The design covers one executable, its client and daemon entry points, management REST and SDK, shared MCP tools, ACP connections and the daemon's SQLite database. Devices can update independently. Agents and their harnesses execute work. Callers coordinate agents and combine results. The [recorded acceptance results](../../../docs/delivery.md#verified-implementation) identify the tested baseline.
