-- Preserve the v2 Work identity and session evidence while allowing an empty Work.
ALTER TABLE works RENAME TO works_v2;
CREATE TABLE works (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), agent_id TEXT,
    request_key TEXT NOT NULL, input_digest TEXT NOT NULL, input_body TEXT NOT NULL REFERENCES payloads(id),
    input_given INTEGER NOT NULL CHECK (input_given IN (0,1)),
    state TEXT NOT NULL CHECK (state IN ('active','closed')),
    workspace_mode TEXT NOT NULL CHECK (workspace_mode IN ('existing','managed')),
    workspace_state TEXT NOT NULL CHECK (workspace_state IN ('reserved','ready','failed','unknown','removed')),
    workspace_path TEXT NOT NULL, workspace_owner TEXT REFERENCES payloads(id), workspace_reason TEXT,
    retention_ms INTEGER NOT NULL CHECK (retention_ms >= 0),
    session_id TEXT UNIQUE, open_operation_id TEXT, input_operation_id TEXT,
    backend_started_at INTEGER, backend_released_at INTEGER, backend_unproven_at INTEGER,
    cleanup_state TEXT CHECK (cleanup_state IN ('retained','pending','removing','blocked','removed')),
    cleanup_reason TEXT, cleanup_body TEXT REFERENCES payloads(id), cleanup_at INTEGER,
    actor TEXT NOT NULL, credential_id TEXT REFERENCES owner_credentials(id),
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
    closed_at INTEGER, closed_by TEXT, closed_credential_id TEXT REFERENCES owner_credentials(id),
    tree_revision INTEGER NOT NULL DEFAULT 0, result_member_id TEXT, correlation_key TEXT,
    initial_key_map TEXT REFERENCES payloads(id),
    UNIQUE(project_id,request_key), UNIQUE(project_id,id),
    FOREIGN KEY(project_id,agent_id) REFERENCES agents(project_id,id),
    FOREIGN KEY(project_id,session_id) REFERENCES sessions(project_id,id),
    FOREIGN KEY(project_id,open_operation_id) REFERENCES operations(project_id,id),
    FOREIGN KEY(project_id,input_operation_id) REFERENCES operations(project_id,id),
    CHECK ((state='closed') = (closed_at IS NOT NULL)),
    CHECK ((state='closed') = (cleanup_state IS NOT NULL)),
    CHECK (workspace_mode='managed' OR (workspace_state='ready' AND workspace_owner IS NULL)),
    CHECK (workspace_mode='existing' OR workspace_state NOT IN ('ready','removed') OR workspace_owner IS NOT NULL),
    CHECK ((session_id IS NULL) = (open_operation_id IS NULL)),
    CHECK (session_id IS NULL OR workspace_state IN ('ready','removed')),
    CHECK (input_operation_id IS NULL OR (session_id IS NOT NULL AND input_given=1)),
    CHECK (backend_released_at IS NULL OR backend_started_at IS NOT NULL),
    CHECK (backend_unproven_at IS NULL OR backend_started_at IS NOT NULL)
) STRICT;
INSERT INTO works SELECT *, 1, NULL, NULL, NULL FROM works_v2;
DROP TABLE works_v2;
CREATE UNIQUE INDEX managed_workspace_paths ON works(workspace_path) WHERE workspace_mode='managed';
CREATE INDEX work_cleanup ON works(cleanup_state,closed_at) WHERE cleanup_state IN ('pending','removing');
CREATE UNIQUE INDEX active_work_correlation ON works(project_id,correlation_key)
    WHERE state='active' AND correlation_key IS NOT NULL;

CREATE TABLE work_nodes (
    id TEXT PRIMARY KEY, work_id TEXT NOT NULL, project_id TEXT NOT NULL, agent_id TEXT NOT NULL,
    parent_id TEXT, name TEXT NOT NULL, responsibility TEXT NOT NULL, subtree_name TEXT,
    session_id TEXT UNIQUE, open_operation_id TEXT,
    backend_started_at INTEGER, backend_released_at INTEGER, backend_unproven_at INTEGER,
    retired_at INTEGER,
    UNIQUE(work_id,id),
    FOREIGN KEY(project_id,work_id) REFERENCES works(project_id,id),
    FOREIGN KEY(project_id,agent_id) REFERENCES agents(project_id,id),
    FOREIGN KEY(work_id,parent_id) REFERENCES work_nodes(work_id,id) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(project_id,session_id) REFERENCES sessions(project_id,id),
    FOREIGN KEY(project_id,open_operation_id) REFERENCES operations(project_id,id),
    CHECK ((session_id IS NULL) = (open_operation_id IS NULL))
) STRICT;
CREATE INDEX work_nodes_topology ON work_nodes(work_id,retired_at,parent_id);
INSERT INTO work_nodes(id,work_id,project_id,agent_id,name,responsibility,session_id,open_operation_id,
                       backend_started_at,backend_released_at,backend_unproven_at)
    SELECT lower(hex(randomblob(16))),w.id,w.project_id,w.agent_id,a.display_name,a.role,w.session_id,w.open_operation_id,
           w.backend_started_at,w.backend_released_at,w.backend_unproven_at
    FROM works w JOIN agents a ON a.project_id=w.project_id AND a.id=w.agent_id;

CREATE TABLE work_tree_writes (
    sequence INTEGER PRIMARY KEY, work_id TEXT NOT NULL REFERENCES works(id),
    caller TEXT NOT NULL, request_key TEXT NOT NULL, digest TEXT NOT NULL,
    operation TEXT NOT NULL, tree_revision INTEGER NOT NULL, response TEXT NOT NULL REFERENCES payloads(id),
    created_at INTEGER NOT NULL,
    UNIQUE(work_id,caller,request_key)
) STRICT;

CREATE TABLE work_entries (
    sequence INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, work_id TEXT NOT NULL REFERENCES works(id),
    request_key TEXT NOT NULL, digest TEXT NOT NULL, content TEXT NOT NULL REFERENCES payloads(id),
    actor TEXT NOT NULL, credential_id TEXT REFERENCES owner_credentials(id), created_at INTEGER NOT NULL,
    UNIQUE(work_id,id), UNIQUE(work_id,request_key)
) STRICT;

CREATE TABLE work_deliveries (
    work_id TEXT NOT NULL, entry_id TEXT NOT NULL, member_id TEXT NOT NULL,
    operation_id TEXT NOT NULL UNIQUE REFERENCES operations(id),
    PRIMARY KEY(entry_id,member_id),
    FOREIGN KEY(work_id,entry_id) REFERENCES work_entries(work_id,id),
    FOREIGN KEY(work_id,member_id) REFERENCES work_nodes(work_id,id)
) STRICT;
CREATE INDEX work_delivery_member ON work_deliveries(work_id,member_id);
