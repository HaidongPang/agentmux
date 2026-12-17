## ADDED Requirements

### Requirement: Manage a Work's Agent tree

AgentMux SHALL create and manage one live tree of configured agents under a Work and SHALL expose the tree through REST, CLI, and MCP.

#### Scenario: Instantiate the same topology from either TreeSpec form

- **WHEN** an authorized caller creates a Work with a valid adjacency list or adjacency matrix and declared roots
- **THEN** the daemon stores the effective tree and returns stable member IDs
- **AND** invalid graphs fail without a partial tree or an Agent launch
- **AND** a single-agent Work and a migrated single-member Work use the same tree model

#### Scenario: Edit a branch safely

- **WHEN** an authorized caller moves a branch with the current tree revision
- **THEN** the membership transaction keeps instance and session IDs
- **AND** a stale revision, a cycle, or a cross-Work member fails
- **AND** an identical retry returns the original mutation receipt

#### Scenario: Retire a member or delete a tree

- **WHEN** an authorized caller removes a leaf, a subtree, or the live tree
- **THEN** retired nodes no longer receive Work inputs
- **AND** their sessions and observed history remain addressable
- **AND** an active or unverified member process can still prevent managed cleanup

### Requirement: Deliver addressed Work input

AgentMux SHALL commit one Work entry and a delivery for each selected current member. The daemon SHALL report the accepted entry separately from its per-member session outcomes.

#### Scenario: One round has multiple recipients

- **WHEN** an authorized caller sends input to a set of member IDs or to the default roots
- **THEN** each selected member receives the input through its own session at most once under a matching request key
- **AND** reapplying a connection or restarting the daemon preserves the delivery and its evidence
- **AND** a member from another Work invalidates the whole request

### Requirement: Subscribe to normalized project events

AgentMux SHALL accept and deduplicate normalized events and SHALL evaluate configured subscriptions. The daemon SHALL expose the disposition of each subscription, selected Work, entry, and delivery evidence.

#### Scenario: New and follow-up events for the same PR

- **WHEN** two distinct matching events have the same project and correlation key, including concurrent arrivals
- **THEN** both attach to the same active Work
- **AND** the first event uses the configured TreeSpec only if the Work must be created
- **AND** an event replay returns the original disposition and never adds a duplicate entry
- **AND** closing that Work permits a later distinct event to open a new Work for the key

#### Scenario: Retry an event across recovery

- **WHEN** processing stops after the event or its assignment has been committed
- **THEN** recovery continues with the same recorded assignment or reports a durable failure
- **AND** the event is inspectable without claiming a backend delivery was accepted unless that evidence was recorded
