# AgentMux project guidelines

Use **AgentMux** for the product name and `agentmux` for the directory and executable. Each target platform ships one binary. `agentmux daemon` runs the service. The management commands and `agentmux mcp` connect as clients. The root is a Rust workspace. Run `python3 tooling/prepare-assets.py` on a fresh checkout, build with `cargo build --locked`, and run unit and binary acceptance tests with `cargo test --locked --workspace`. The binary tests use Python 3 and OpenSSL. The Work tests also use Git.

## Language

Use English for all repository content, including documentation, diagrams, code comments, user-visible text, examples, fixtures, filenames and new research notes. Use Chinese when discussing work or reporting results to the project owner.

## Contributions

Read and follow [CONTRIBUTING.md](CONTRIBUTING.md) for every contribution. It defines branch names, commit messages, issue and pull request formats, verification, and release promotion. Enable the repository's commit hook when setting up a checkout.

## Project map

- Start with the [README](README.md). See [architecture](docs/architecture.md) for module and data ownership, the [CLI guide](docs/cli.md) for terminal and MCP access, the [session contract](docs/session-contract.md) for shared behavior, and [delivery](docs/delivery.md) for acceptance evidence.
- Maintain design documents in Markdown. Keep the [layered class diagram](docs/architecture.md#layered-class-diagram), its editable Mermaid source, the runtime diagram and the corresponding contracts in sync. Read the layers from top to bottom as Client, daemon management and Agent access.
- Use relative links from project documents. Keep working notes, downloaded source snapshots, website caches and raw experiment transcripts outside the project.
- Keep OpenSpec on `develop` and its working branches. Keep `master` and release history free of OpenSpec. Keep assistant-specific settings out of Git.

## Design and implementation

- Put CLI and MCP frontends in `agentmux-client`, management behavior in `agentmux-server`, and Agent protocol implementations in `agentmux-drivers`. The root executable composes the crates. Keep server dependencies on storage and drivers behind the ports in `agentmux-core`.
- The approved management REST stack is Axum with utoipa and utoipa-axum. Generate the Rust SDK from the exported OpenAPI document. Keep HTTP DTOs and generated types at the transport boundary. The shared management contract uses transport-independent types. Run `tooling/generate-sdk.sh --check` after changing the published contract.
- Name management operations by verb and resource. Use `List` for collection reads, `Get` for individual resources, `Create` for POST to a collection, `Put` for a known resource URI and `Update` or `Delete` for PATCH or DELETE. Keep custom lifecycle verbs explicit. Generate `<Operation>Request` and `<Operation>Response` types, name JSON request bodies `<Operation>Body`, and use stable names for shared schemas. Tag each OpenAPI operation with its target resource and include that tag in the Redoc sidebar groups.
- The daemon owns sessions and permissions. Its management API supports a Unix socket alongside optional HTTP(S) listeners. Every network listener also serves MCP tools and App resources at `/mcp`.
- Users install and update the executable with their own tools. Only the daemon reads `PRAGMA user_version` in `~/.agentmux/agentmux.db` and migrates supported older schemas before serving. The daemon reads `daemon.toml` and clients read `client.toml`.
- Management commands and the `mcp` subcommand share connection settings. The default is a local Unix socket. `--host` specifies an HTTP(S) base URL. `agentmux mcp` serves stdio by default, or HTTP `/mcp` with `--listen HOST:PORT`. Both MCP entry points share tools and App resources and enforce the target daemon's authorization rules.
- The management core uses ACP v2 session semantics. The v1 backend handles v1 differences. The caller selects agents, orchestrates tasks and combines results. Agents and their harnesses own model context and tool execution.
- Keep MCP App TypeScript under `mcp-app/src/`. The asset preparation command generates the HTML and Redoc JavaScript for Cargo to embed. Use `npm --prefix mcp-app run check` to check the bundled views.
- When changing input, cancellation, approvals, recovery or events, check both the stored record and what clients can observe. Verify message insertion, actual execution and recovery separately against protocol records.
- Negotiate versions and capabilities against real backends and preserve requested permission boundaries. Update the affected design pages and acceptance scenarios when dependencies or behavior change.
- State the decision and use case first. Distinguish approved design, verified behavior and open questions. Record which checks actually ran.

## Acceptance

Record the platform, backend, transport and observed outcome in [delivery](docs/delivery.md). Acceptance covers local and cross-machine CLI use, built-in MCP, client-hosted stdio and HTTP MCP, and real ACP backends.
