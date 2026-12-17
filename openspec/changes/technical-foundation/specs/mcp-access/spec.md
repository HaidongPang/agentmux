# Local and remote access

## Purpose

One owner can operate the same daemon from a terminal or an MCP host. Devices retain their own connection settings and update independently. Switching entry points preserves session identity and caller authorization.

## ADDED Requirements

### Requirement: One executable provides three entry points
AgentMux SHALL provide the daemon, management CLI and MCP server through one executable. The daemon reads server settings and the other entry points read client settings. Explicit flags override files, and files override built-in defaults.

#### Scenario: External update
- **WHEN** the owner replaces the executable with a release manager and restarts the daemon
- **THEN** the daemon checks the local database schema before serving and remote clients connect through the management API

### Requirement: Tools and App resources are available at either MCP entry point
Each daemon HTTP(S) listener SHALL expose tools and App resources at `/mcp`. A standalone client SHALL default to a local Unix socket upstream and stdio MCP downstream. Its upstream HTTP(S) and downstream HTTP choices are independent.

#### Scenario: Switch endpoints and take over
- **WHEN** a user creates a session through built-in MCP and a second machine serves MCP over stdio or HTTP
- **THEN** both endpoints can read the same session and card, and stopping the bridge leaves the daemon holding the session

### Requirement: Enforce caller identity and server negotiation at every entry point
Management requests SHALL stay within the authenticated caller's scope. Only the local owner may issue or revoke device credentials. Clients SHALL validate the daemon release before interpreting each response and send the negotiated release on writes. MCP SHALL advertise the intersection of supported and permitted tools.

#### Scenario: The server changes after negotiation
- **WHEN** the server release changes after negotiation and the client sends a write using the previously negotiated version
- **THEN** the daemon returns HTTP 412 with its actual version before it registers or dispatches the operation

#### Scenario: Two devices have distinct credentials
- **WHEN** the local owner issues a device credential and the remote device imports it for a selected HTTP or HTTPS base URL
- **THEN** the daemon checks its validity and purpose, and revocation invalidates subsequent requests and active event subscriptions for that device

#### Scenario: The bridge authenticates both hops
- **WHEN** a host uses HTTP MCP exposed by another machine
- **THEN** the bridge authenticates the inbound caller, uses the upstream credential for its selected target and preserves that caller's effective restrictions
