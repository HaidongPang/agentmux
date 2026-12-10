ALTER TABLE projects ADD COLUMN workspace_json TEXT NOT NULL DEFAULT '{}';
CREATE TABLE works (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), agent_id TEXT NOT NULL,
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
CREATE UNIQUE INDEX managed_workspace_paths ON works(workspace_path) WHERE workspace_mode='managed';
CREATE INDEX work_cleanup ON works(cleanup_state,closed_at) WHERE cleanup_state IN ('pending','removing');
