# Technical foundation tasks

The completed items record the implementation and its verified REST and SDK boundary. The domain contract is independent of SQLite, HTTP, MCP and ACP.

## 1. Management foundation

- [x] 1.1 Establish a single binary, typed configuration and dependency boundaries. Verify builds, subcommand help, overrides and errors.
- [x] 1.2 Implement the management store, instance lock, schema detection and transactional migration. Test reopen, unrecognized and newer databases, and constraints.
- [x] 1.3 Register stable projects, agents and immutable launch-profile revisions. Check identity across restarts, duplicate names and project boundaries.

## 2. Sessions and backends

- [x] 2.1 Negotiate ACP over stdio and support native open, input and updates. Check stable IDs, duplicate keys and natural completion racing cancellation.
- [x] 2.2 Support permission requests, elicitation, delivery on the original connection, withdrawal and disconnect. Verify that concurrent answers produce at most one downstream response.
- [x] 2.3 Persist v1 history, per-session FIFO, unknown queue heads and recovery. Check independent sessions and restart windows.

## 3. Management and observation

- [x] 3.1 Implement consistent snapshots, cursors, paged events, SSE and replay switching. Test takeover during replay and resumption after disconnect.
- [x] 3.2 Serve the Unix socket alongside HTTP/HTTPS, with device pairing and version middleware. Test revocation, headers on errors and write preconditions.
- [x] 3.3 Provide management commands, credential import, session control and observation. Verify that commands operate only on the selected daemon.

## 4. MCP and end-to-end acceptance

- [x] 4.1 Share rmcp tools and App resources across built-in and client-hosted stdio/HTTP entry points. Verify tool intersection, inbound identity and card resources.
- [x] 4.2 Exercise both ACP versions, role-specific configuration, handoff, restart and failure scenarios with the executable. Document fixture, real-backend, host and cross-machine coverage separately.

## 5. Approved REST and class design

- [x] 5.1 Register management resource routes with Axum and utoipa-axum and export OpenAPI with explicit operation IDs and typed responses.
- [x] 5.2 Generate the Rust SDK, bind it behind `SdkClient` and exercise the same operation over a Unix socket and network HTTP(S).
- [x] 5.3 Verify that remote CLI/MCP and the built-in MCP frontend share management authorization and that backend selection remains at the ACP handshake boundary. Compare the resulting interfaces with the [class diagram](../../../docs/architecture.md#layered-class-diagram).
