CREATE TABLE incoming_events (
    sequence INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, project_id TEXT NOT NULL REFERENCES projects(id),
    source TEXT NOT NULL, source_id TEXT NOT NULL, body TEXT NOT NULL REFERENCES payloads(id),
    actor TEXT NOT NULL, credential_id TEXT REFERENCES owner_credentials(id), received_at INTEGER NOT NULL,
    UNIQUE(project_id,source,source_id), UNIQUE(project_id,id)
) STRICT;
CREATE INDEX normalized_event_feed ON incoming_events(project_id,sequence);

CREATE TABLE project_event_assignments (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL, event_id TEXT NOT NULL,
    subscription_id TEXT NOT NULL, correlation_key TEXT, work_id TEXT, entry_id TEXT,
    state TEXT NOT NULL CHECK (state IN ('pending','admitted','skipped','failed')),
    reason TEXT, updated_at INTEGER NOT NULL,
    UNIQUE(project_id,event_id,subscription_id),
    FOREIGN KEY(project_id,event_id) REFERENCES incoming_events(project_id,id),
    FOREIGN KEY(project_id,work_id) REFERENCES works(project_id,id),
    FOREIGN KEY(work_id,entry_id) REFERENCES work_entries(work_id,id),
    CHECK (state<>'admitted' OR (entry_id IS NOT NULL AND work_id IS NOT NULL))
) STRICT;
CREATE INDEX pending_event_assignments ON project_event_assignments(state) WHERE state='pending';
