ALTER TABLE works ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1);

CREATE TABLE work_messages (
    sequence INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    work_id TEXT NOT NULL REFERENCES works(id),
    sender_id TEXT,
    recipient_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    credential_id TEXT REFERENCES owner_credentials(id),
    caller TEXT NOT NULL,
    request_key TEXT NOT NULL,
    digest TEXT NOT NULL,
    text_body TEXT NOT NULL REFERENCES payloads(id),
    entry_id TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    UNIQUE(work_id,caller,request_key),
    FOREIGN KEY(work_id,sender_id) REFERENCES work_nodes(work_id,id),
    FOREIGN KEY(work_id,recipient_id) REFERENCES work_nodes(work_id,id),
    FOREIGN KEY(work_id,entry_id) REFERENCES work_entries(work_id,id)
) STRICT;
CREATE INDEX work_message_inbox ON work_messages(work_id,recipient_id,sequence);

CREATE TABLE work_results (
    work_id TEXT PRIMARY KEY REFERENCES works(id),
    text_body TEXT NOT NULL REFERENCES payloads(id),
    entry_id TEXT,
    actor TEXT NOT NULL,
    credential_id TEXT REFERENCES owner_credentials(id),
    member_id TEXT,
    submitted_at INTEGER NOT NULL,
    FOREIGN KEY(work_id,entry_id) REFERENCES work_entries(work_id,id),
    FOREIGN KEY(work_id,member_id) REFERENCES work_nodes(work_id,id)
) STRICT;

CREATE TABLE work_result_writes (
    sequence INTEGER PRIMARY KEY,
    work_id TEXT NOT NULL REFERENCES works(id),
    caller TEXT NOT NULL,
    request_key TEXT NOT NULL,
    digest TEXT NOT NULL,
    response TEXT NOT NULL REFERENCES payloads(id),
    created_at INTEGER NOT NULL,
    UNIQUE(work_id,caller,request_key)
) STRICT;
