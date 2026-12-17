## ADDED Requirements

### Requirement: Start and inspect a Work in an existing workspace

AgentMux SHALL allow an authorized caller to start and inspect a durable single-member Work using CLI, REST, or MCP and bind it to an existing directory on the daemon host. It SHALL verify the canonical path against the Project's allowed root and reuse the persisted workspace for its Session.

#### Scenario: An existing checkout contains uncommitted changes

- **WHEN** an authorized caller runs `agentmux work create --project demo --agent reviewer --cwd . --text "Review my changes"` from an existing checkout using the local socket
- **THEN** the daemon records a Work and its canonical workspace
- **AND** the selected Agent's process and ACP session use that directory and receive the input before any processing completion is reported

#### Scenario: An absolute daemon path is selected remotely

- **WHEN** an authorized remote caller creates a Work in `existing` mode with a daemon-host absolute path
- **THEN** the Work binds that path using the same verification and launcher as the CLI
- **AND** a relative path or a canonical path outside the Project boundary is rejected before starting an Agent

#### Scenario: Creation is retried or the daemon restarts

- **WHEN** an identical authorized creation request is retried with the same idempotency key, or an existing Work is loaded after restart
- **THEN** the originally stored workspace and Work identity are observed
- **AND** the retry does not create another Work or resubmit the initial input
- **AND** reusing the key with different parameters is rejected

### Requirement: Provision an optional managed workspace

AgentMux SHALL support a Work selecting a daemon-managed independent Git checkout for a Project configured for managed workspaces. The daemon SHALL track its ownership and guard Git and filesystem effects against retries and invalid paths.

#### Scenario: Two managed Works prepare independent checkouts

- **WHEN** two Work creations for the same configured Git Project select `managed`
- **THEN** the daemon prepares separate directories on its host and persists each Work's binding
- **AND** a managed binding is used once for the corresponding session
- **AND** an unavailable provider or directory is reported without launching an Agent in a fallback directory

### Requirement: Close Work without removing user-owned directories

AgentMux SHALL close intake for a Work and persist its status. It SHALL preserve existing directories regardless of the Work's retention. It SHALL remove only a verified, clean managed checkout provisioned for that Work, after retention has elapsed and the backend no longer uses it.

#### Scenario: Existing directory stays available after closure

- **WHEN** a Work using an existing directory is closed
- **THEN** the Work reports its closed state
- **AND** the directory and its files remain available

#### Scenario: Managed cleanup depends on ownership and release

- **WHEN** a closed managed Work's eligible cleanup runs
- **THEN** the daemon can remove its own clean checkout after verifying its recorded binding and backend release
- **AND** a dirty, replaced, foreign, or active checkout remains intact with a reported cleanup state

#### Scenario: The checkout contains an ignored artifact

- **WHEN** a managed checkout contains a local file ignored by Git
- **THEN** cleanup reports the artifact and keeps the file with the checkout

#### Scenario: The daemon loses a backend before initialization completes

- **WHEN** the daemon starts a backend in a managed checkout and restarts without observing that backend exit
- **THEN** cleanup retains the checkout with an unverified exit status
- **AND** observing a later backend exit does not supply evidence for the earlier process
