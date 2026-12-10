CREATE TABLE store_meta (
    instance_id TEXT PRIMARY KEY, stream_epoch TEXT NOT NULL,
    high_seq INTEGER NOT NULL DEFAULT 0, pruned_through INTEGER NOT NULL DEFAULT 0,
    CHECK (0 <= pruned_through AND pruned_through <= high_seq)
) STRICT;
CREATE UNIQUE INDEX single_store ON store_meta ((1));
CREATE TABLE payloads (
    id TEXT PRIMARY KEY, media_type TEXT NOT NULL, byte_len INTEGER NOT NULL CHECK(byte_len >= 0),
    inline_bytes BLOB, relative_path TEXT, created_at INTEGER NOT NULL,
    CHECK ((inline_bytes IS NULL) <> (relative_path IS NULL))
) STRICT;
CREATE TABLE owner_credentials (
    id TEXT PRIMARY KEY, device_name TEXT NOT NULL, token_digest TEXT NOT NULL UNIQUE,
    audience TEXT NOT NULL, issued_at INTEGER NOT NULL, expires_at INTEGER, revoked_at INTEGER
) STRICT;
CREATE TABLE projects (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, root_realpath TEXT NOT NULL, policy_json TEXT NOT NULL,
    created_at INTEGER NOT NULL, archived_at INTEGER
) STRICT;
CREATE TABLE launch_profiles (
    project_id TEXT NOT NULL REFERENCES projects(id), profile_id TEXT NOT NULL, rev INTEGER NOT NULL,
    name TEXT NOT NULL, executable TEXT NOT NULL, argv_json TEXT NOT NULL, cwd_policy_json TEXT NOT NULL,
    env_json TEXT NOT NULL, secret_refs_json TEXT NOT NULL, permissions_json TEXT NOT NULL,
    compat_json TEXT NOT NULL, build_fingerprint TEXT NOT NULL,
    PRIMARY KEY(project_id,profile_id,rev)
) STRICT;
CREATE TABLE agents (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), profile_id TEXT NOT NULL,
    profile_rev INTEGER NOT NULL, display_name TEXT NOT NULL, role TEXT NOT NULL, tags_json TEXT NOT NULL,
    archived_at INTEGER, UNIQUE(project_id,id),
    FOREIGN KEY(project_id,profile_id,profile_rev) REFERENCES launch_profiles(project_id,profile_id,rev)
) STRICT;
CREATE TABLE connections (
    id TEXT PRIMARY KEY, agent_id TEXT NOT NULL REFERENCES agents(id), profile_id TEXT NOT NULL,
    profile_rev INTEGER NOT NULL, peer_impl TEXT NOT NULL, protocol_version INTEGER NOT NULL,
    capabilities_json TEXT NOT NULL, pid INTEGER, opened_at INTEGER NOT NULL, ended_at INTEGER,
    end_reason TEXT, UNIQUE(agent_id,id)
) STRICT;
CREATE TABLE sessions (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL, agent_id TEXT NOT NULL, profile_id TEXT NOT NULL,
    profile_rev INTEGER NOT NULL, effective_config_body TEXT NOT NULL REFERENCES payloads(id),
    backend_scope TEXT NOT NULL, backend_session_id TEXT, parent_id TEXT, connection_id TEXT,
    lifecycle TEXT NOT NULL, control_rev INTEGER NOT NULL DEFAULT 0, active_view_gen INTEGER,
    created_at INTEGER NOT NULL, closed_at INTEGER, UNIQUE(project_id,id), UNIQUE(project_id,agent_id,id),
    UNIQUE(agent_id,backend_scope,backend_session_id), CHECK(parent_id IS NULL OR parent_id <> id),
    FOREIGN KEY(project_id,agent_id) REFERENCES agents(project_id,id),
    FOREIGN KEY(project_id,profile_id,profile_rev) REFERENCES launch_profiles(project_id,profile_id,rev),
    FOREIGN KEY(agent_id,connection_id) REFERENCES connections(agent_id,id),
    FOREIGN KEY(project_id,agent_id,parent_id) REFERENCES sessions(project_id,agent_id,id),
    FOREIGN KEY(id,active_view_gen) REFERENCES view_generations(session_id,gen) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX sessions_by_project ON sessions(project_id,closed_at,created_at);
CREATE INDEX sessions_by_connection ON sessions(connection_id);
CREATE TABLE operations (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), session_id TEXT, kind TEXT NOT NULL,
    scope_id TEXT NOT NULL, request_key TEXT, input_digest TEXT NOT NULL, input_body TEXT REFERENCES payloads(id),
    status TEXT NOT NULL, backend_message_id TEXT, result_body TEXT REFERENCES payloads(id),
    expected_conn TEXT, expected_rev INTEGER, actor TEXT NOT NULL, credential_id TEXT REFERENCES owner_credentials(id),
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
    UNIQUE(project_id,kind,scope_id,request_key), UNIQUE(project_id,id),
    FOREIGN KEY(project_id,session_id) REFERENCES sessions(project_id,id),
    CHECK (status IN ('registered','dispatching','accepted','rejected','unknown','cancelled_before_send','sent'))
) STRICT;
CREATE INDEX pending_operations ON operations(status,created_at);
CREATE TABLE rpc_attempts (
    id TEXT PRIMARY KEY, connection_id TEXT NOT NULL REFERENCES connections(id), operation_id TEXT REFERENCES operations(id),
    session_id TEXT REFERENCES sessions(id), method TEXT NOT NULL, rpc_id_kind TEXT, rpc_id_value TEXT,
    phase TEXT NOT NULL, started_at INTEGER NOT NULL, finished_at INTEGER, error TEXT,
    CHECK ((rpc_id_kind IS NULL) = (rpc_id_value IS NULL)),
    CHECK (rpc_id_kind IS NULL OR rpc_id_kind IN ('number','string')),
    CHECK (method <> 'session/cancel' OR rpc_id_kind IS NULL), UNIQUE(connection_id,id)
) STRICT;
CREATE UNIQUE INDEX outstanding_rpc ON rpc_attempts(connection_id,rpc_id_kind,rpc_id_value)
    WHERE finished_at IS NULL AND rpc_id_kind IS NOT NULL;
CREATE TABLE interactions (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), connection_id TEXT NOT NULL REFERENCES connections(id),
    inbound_id_kind TEXT NOT NULL, inbound_id_value TEXT NOT NULL, kind TEXT NOT NULL,
    session_id TEXT, parent_attempt_id TEXT, question_body TEXT NOT NULL REFERENCES payloads(id),
    state TEXT NOT NULL, selected_by TEXT, credential_id TEXT REFERENCES owner_credentials(id),
    answer_body TEXT REFERENCES payloads(id), selected_at INTEGER, written_at INTEGER,
    CHECK ((session_id IS NULL) <> (parent_attempt_id IS NULL)),
    FOREIGN KEY(project_id,session_id) REFERENCES sessions(project_id,id),
    FOREIGN KEY(connection_id,parent_attempt_id) REFERENCES rpc_attempts(connection_id,id), UNIQUE(project_id,id)
) STRICT;
CREATE UNIQUE INDEX pending_callback ON interactions(connection_id,inbound_id_kind,inbound_id_value) WHERE state IN ('pending','selected');
CREATE INDEX project_interactions ON interactions(project_id,state);
CREATE INDEX session_interactions ON interactions(session_id,state);
CREATE TABLE events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, project_id TEXT NOT NULL REFERENCES projects(id),
    agent_id TEXT, session_id TEXT, connection_id TEXT REFERENCES connections(id),
    operation_id TEXT, interaction_id TEXT, backend_session_id TEXT, source TEXT NOT NULL,
    delivery_mode TEXT NOT NULL, kind TEXT NOT NULL, entity_kind TEXT, entity_key TEXT,
    received_at INTEGER NOT NULL, wire_revision TEXT, body TEXT NOT NULL REFERENCES payloads(id),
    FOREIGN KEY(project_id,agent_id) REFERENCES agents(project_id,id),
    FOREIGN KEY(project_id,session_id) REFERENCES sessions(project_id,id),
    FOREIGN KEY(project_id,operation_id) REFERENCES operations(project_id,id),
    FOREIGN KEY(project_id,interaction_id) REFERENCES interactions(project_id,id)
) STRICT;
CREATE INDEX session_events ON events(session_id,seq);
CREATE TRIGGER advance_watermark AFTER INSERT ON events BEGIN
    UPDATE store_meta SET high_seq=NEW.seq;
END;
CREATE INDEX project_events ON events(project_id,seq);
CREATE TABLE view_generations (
    session_id TEXT NOT NULL REFERENCES sessions(id), gen INTEGER NOT NULL, connection_id TEXT REFERENCES connections(id),
    sync_mode TEXT NOT NULL, state TEXT NOT NULL, started_seq INTEGER NOT NULL, replay_end_seq INTEGER,
    synced_seq INTEGER, completed_at INTEGER, PRIMARY KEY(session_id,gen)
) STRICT;
CREATE UNIQUE INDEX one_building_view ON view_generations(session_id) WHERE state='building';
CREATE TABLE entity_views (
    session_id TEXT NOT NULL, gen INTEGER NOT NULL, kind TEXT NOT NULL, entity_key TEXT NOT NULL,
    body TEXT NOT NULL REFERENCES payloads(id), last_seq INTEGER NOT NULL, last_observed_at INTEGER NOT NULL,
    PRIMARY KEY(session_id,gen,kind,entity_key), FOREIGN KEY(session_id,gen) REFERENCES view_generations(session_id,gen)
) STRICT;
CREATE TABLE compat_sessions (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id), v1_backend_scope TEXT NOT NULL, v1_session_id TEXT,
    next_ordinal INTEGER NOT NULL, context_state TEXT NOT NULL, UNIQUE(v1_backend_scope,v1_session_id)
) STRICT;
CREATE TABLE compat_history (
    session_id TEXT NOT NULL REFERENCES compat_sessions(session_id), ordinal INTEGER NOT NULL, kind TEXT NOT NULL,
    entity_id TEXT NOT NULL, input_key TEXT, input_digest TEXT, body TEXT NOT NULL REFERENCES payloads(id), created_at INTEGER NOT NULL,
    PRIMARY KEY(session_id,ordinal), UNIQUE(session_id,input_key)
) STRICT;
CREATE TABLE compat_dispatch (
    session_id TEXT NOT NULL, input_ordinal INTEGER NOT NULL, state TEXT NOT NULL, attempt_id TEXT REFERENCES rpc_attempts(id),
    started_at INTEGER, ended_at INTEGER, stop_reason TEXT, PRIMARY KEY(session_id,input_ordinal),
    FOREIGN KEY(session_id,input_ordinal) REFERENCES compat_history(session_id,ordinal)
) STRICT;
CREATE INDEX compat_fifo ON compat_dispatch(session_id,state,input_ordinal);
CREATE UNIQUE INDEX one_inflight_v1 ON compat_dispatch(session_id) WHERE state IN ('dispatching','unknown');
