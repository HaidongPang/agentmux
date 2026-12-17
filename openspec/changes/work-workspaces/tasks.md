## 1. Existing Work workflow

- [x] 1.1 Add durable Work registration, retrieval, and single-member launch with a verified existing workspace and persistent idempotency.
- [x] 1.2 Connect the CLI, REST, and MCP entry points to the shared Work operations and send initial input through the durable session submission path.

## 2. Managed workspaces and ownership

- [x] 2.1 Provision and persist separate daemon-owned Git workspaces for configured Projects.
- [x] 2.2 Close Work intake and implement ownership-aware managed cleanup while retaining user directories.

## 3. Verification

- [x] 3.1 Exercise local and remote paths, retry/restart, and existing/managed directory lifecycle. Run the locked test suite and synchronize the English user-facing documentation.
