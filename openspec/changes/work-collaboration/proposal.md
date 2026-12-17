## Why

A Work can already receive input and record delivery. Members need to discover and message one another from their own sessions, and callers need a stable way to publish and read the Work's conclusion. The management contract also needs a generated SDK behind the CLI and MCP relay.

## Capabilities

- A Work member can discover peers and send a durable message to one named member in the same Work.
- An authorized project caller or the designated Work member can publish a conclusion. Readers retrieve it by Work ID during the Work and after closure.
- The Axum routes export their OpenAPI contract. The checked-in Rust SDK is generated from that contract and used by the remote frontend.

## Impact

Add one SQLite migration, member-scoped MCP access at backend session setup and a workspace-local API export and generation workflow. Preserve the current Unix socket, HTTP(S), version checks, workspace ownership and session semantics.
