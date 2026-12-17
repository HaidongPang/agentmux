## ADDED Requirements

### Requirement: Addressed member messaging

AgentMux SHALL advertise scoped collaboration tools to backend sessions that belong to a live Work member and SHALL persist each message and its delivery evidence.

#### Scenario: A member asks a peer to help

- **WHEN** a live member discovers a peer and sends a message to its instance ID
- **THEN** the daemon records the authenticated sender and explicit recipient in that Work
- **AND** the recipient's session receives the message through its session submission path
- **AND** the message and its delivery remain readable after restart

#### Scenario: Reject an invalid or retired scope

- **WHEN** a member attempts to address a different Work or use a retired membership
- **THEN** the operation is rejected before registering a delivery
- **AND** a retry of an admitted message with the original identity and payload does not create another delivery

### Requirement: Publish and retain a Work conclusion

AgentMux SHALL let an authorized project caller or designated live member publish a Work result with revision and idempotency preconditions.

#### Scenario: A designated member publishes the outcome

- **WHEN** the designated member publishes its conclusion at the current Work revision
- **THEN** the Work snapshot exposes the text, authorship and reviewed Entry
- **AND** later input retains that result until it is revised
- **AND** a repeated request returns the same receipt and a fresh stale write fails
- **AND** closing and reopening observation of the Work preserves the conclusion

### Requirement: Generate the management SDK from OpenAPI

AgentMux SHALL export the routed management contract and use a generated Rust SDK for management calls through local and remote frontends.

#### Scenario: Check generated artifacts and both transports

- **WHEN** the export and generation workflow runs again on the same source
- **THEN** the checked-in OpenAPI and SDK are reproducible
- **AND** the generated client can invoke a management operation over Unix socket and network HTTP(S)
- **AND** the frontend checks the negotiated release headers before decoding either success or failure
