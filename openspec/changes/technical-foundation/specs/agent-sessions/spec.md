# Agent sessions and control

## Purpose

Users select a managed agent within a project and share stable session, submission and approval identities across entry points. The service reports execution from protocol evidence and preserves records across concurrency, disconnects and restarts.

## ADDED Requirements

### Requirement: Launch from owner configuration and negotiated capabilities
The daemon SHALL launch an agent with registered executable arguments inside a permitted project directory, negotiate ACP, and maintain distinct identities for the session, backend ID and connection generation. The caller orchestrates across agents.

#### Scenario: A project requires restricted execution
- **WHEN** the selected profile cannot enforce the required project restrictions
- **THEN** launch fails with a reason before the backend executes the request

### Requirement: Record registration and execution independently
The service SHALL deduplicate creation and input by scope, request key and parameters. Native v2 confirms acceptance through an insertion receipt. The v1 adapter persists the message before ordered dispatch. An unknown downstream outcome SHALL be preserved.

#### Scenario: Retrying a request
- **WHEN** two frontends send identical input with the same key and later use that key with different input
- **THEN** the first two calls return the same submission, the last call returns a conflict, and the confirmed user message appears once

#### Scenario: Interrupted v1 queue head
- **WHEN** a dispatched v1 input loses its connection before the outcome is known
- **THEN** its execution remains unknown and later inputs in that session cannot pass it while other sessions continue

### Requirement: Bind control and reverse requests to their connection
The service SHALL check the control version, connection generation and reverse-request scope. An approval SHALL receive at most one answer. The service SHALL distinguish a cancellation notification write from a confirmed cancelled foreground.

#### Scenario: Natural completion races cancellation
- **WHEN** the daemon writes a cancellation notification without a request ID and the agent reports natural completion
- **THEN** the operation records that the notification was sent and the foreground retains the actual stop reason

#### Scenario: Approval withdrawn
- **WHEN** the agent withdraws a pending approval on its original connection before another device answers
- **THEN** both frontends remove it from pending items, the late answer fails, and the original request receives at most one response

#### Scenario: Resume a previous session
- **WHEN** the daemon restarts and attempts to reconnect to the original backend session
- **THEN** success preserves the platform ID with a new connection generation, and failed resume leaves stored history readable
