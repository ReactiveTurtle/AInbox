CREATE TABLE consumers (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    inbox TEXT NOT NULL,
    key_hash BLOB NOT NULL UNIQUE CHECK (length(key_hash) = 32),
    can_read INTEGER NOT NULL CHECK (can_read IN (0, 1)),
    can_publish INTEGER NOT NULL CHECK (can_publish IN (0, 1)),
    revoked_at_millis INTEGER,
    UNIQUE (inbox, name),
    CHECK (can_read OR can_publish)
) STRICT;

CREATE TABLE notifications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    publisher_id INTEGER NOT NULL REFERENCES consumers(id),
    external_id TEXT NOT NULL,
    title TEXT NOT NULL,
    message TEXT NOT NULL,
    session_id TEXT,
    created_at_millis INTEGER NOT NULL,
    read_at_millis INTEGER,
    UNIQUE (publisher_id, external_id)
) STRICT;

CREATE TABLE notification_outbox (
    notification_id INTEGER PRIMARY KEY REFERENCES notifications(id),
    created_at_millis INTEGER NOT NULL
) STRICT;
