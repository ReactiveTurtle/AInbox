-- Existing identities/grants remain unchanged; action permission is opt-in.
ALTER TABLE inbox_client_grants ADD COLUMN can_create_task INTEGER NOT NULL DEFAULT 0 CHECK(can_create_task IN(0,1));
ALTER TABLE inbox_client_grants ADD COLUMN can_answer_questions INTEGER NOT NULL DEFAULT 0 CHECK(can_answer_questions IN(0,1));

-- Reverse credentials themselves belong to the OS store, never SQLite.
CREATE TABLE producer_action_connections (
    publisher_id INTEGER PRIMARY KEY REFERENCES integrations(consumer_id),
    route_key TEXT NOT NULL CHECK(length(route_key)=64 AND route_key NOT GLOB '*[^a-f0-9]*'),
    credential_ref TEXT NOT NULL CHECK(length(credential_ref)>0),
    key_hash BLOB NOT NULL CHECK(length(key_hash)=32),
    disabled_at_millis INTEGER
);

CREATE TABLE consumer_actions (
    client_id INTEGER NOT NULL REFERENCES inbox_clients(id),
    operation_id TEXT NOT NULL,
    notification_id INTEGER NOT NULL REFERENCES notifications(id),
    dispatch_id TEXT NOT NULL UNIQUE,
    payload TEXT NOT NULL CHECK(json_valid(payload) AND json_type(payload)='object'),
    state TEXT NOT NULL CHECK(state IN('pending','dispatching','accepted','stale','rejected','unknown')),
    reason TEXT,
    created_at_millis INTEGER NOT NULL,
    PRIMARY KEY(client_id,operation_id)
);
CREATE UNIQUE INDEX one_live_consumer_action ON consumer_actions(notification_id)
    WHERE state IN('pending','dispatching','accepted','unknown');
CREATE TABLE consumer_action_outbox (
    dispatch_id TEXT PRIMARY KEY REFERENCES consumer_actions(dispatch_id),
    created_at_millis INTEGER NOT NULL,
    started_at_millis INTEGER
);
