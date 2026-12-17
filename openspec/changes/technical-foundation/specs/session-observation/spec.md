# Persistence, events and snapshots

## Purpose

A caller can close chat, switch devices or open a session during history replay and still read a consistent committed record. The daemon owns and migrates the management database. Clients read snapshots and resume by cursor.

## ADDED Requirements

### Requirement: Open the database according to its schema version
The daemon SHALL hold the management-directory lock and create or upgrade a recognized database transactionally. An unrecognized database, a newer schema or a failed migration SHALL prevent serving and agent dispatch.

#### Scenario: Migration interrupted
- **WHEN** a migration is interrupted before commit
- **THEN** schema, data and version retain their previously committed state and startup can retry

### Requirement: Queries and subscriptions read the same history
Session details SHALL return a committed snapshot, view generation and cursor together. CLI SSE and MCP pagination SHALL read events strictly after the cursor and reject expired or incorrectly scoped cursors.

#### Scenario: Catch up after a snapshot
- **WHEN** a client disconnects after obtaining a snapshot while the daemon continues receiving messages
- **THEN** the saved cursor allows it to read subsequent updates and ending observation leaves execution under backend control

### Requirement: Switch views after complete replay
The daemon SHALL switch the active snapshot atomically after replay and state synchronization succeed and record `view_replaced`. Subscribers SHALL continue from the replacement snapshot's cursor. Failed replay SHALL preserve the previous view.

#### Scenario: Take over during replay
- **WHEN** a client has opened the old snapshot and a new generation completes history recovery and becomes active
- **THEN** CLI and MCP can both observe the switch, fetch the recovered messages and resume live updates from the new snapshot
