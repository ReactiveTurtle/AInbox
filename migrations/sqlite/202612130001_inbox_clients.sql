-- API-consumer identities are not publishers, even when numeric IDs happen to match.
CREATE TABLE inbox_clients (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 120),
    key_hash BLOB NOT NULL UNIQUE CHECK (length(key_hash) = 32),
    created_at_millis INTEGER NOT NULL,
    revoked_at_millis INTEGER
) STRICT;

-- Presence grants read access to exactly one inbox; there is no wildcard/default grant.
CREATE TABLE inbox_client_grants (
    client_id INTEGER NOT NULL REFERENCES inbox_clients(id) ON DELETE CASCADE,
    inbox TEXT NOT NULL CHECK (length(inbox) BETWEEN 1 AND 120),
    can_mark_read INTEGER NOT NULL CHECK (can_mark_read IN (0,1)),
    PRIMARY KEY (client_id, inbox)
) STRICT;
