CREATE TABLE ainbox.consumers (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name TEXT NOT NULL,
    inbox TEXT NOT NULL,
    key_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(key_hash) = 32),
    can_read BOOLEAN NOT NULL,
    can_publish BOOLEAN NOT NULL,
    revoked_at_millis BIGINT,
    UNIQUE (inbox, name),
    CHECK (can_read OR can_publish)
);

CREATE TABLE ainbox.notifications (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    publisher_id BIGINT NOT NULL REFERENCES ainbox.consumers(id),
    external_id TEXT NOT NULL,
    title TEXT NOT NULL,
    message TEXT NOT NULL,
    session_id TEXT,
    created_at_millis BIGINT NOT NULL DEFAULT (floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT),
    UNIQUE (publisher_id, external_id)
);

CREATE TABLE ainbox.notification_receipts (
    consumer_id BIGINT NOT NULL REFERENCES ainbox.consumers(id),
    notification_id BIGINT NOT NULL REFERENCES ainbox.notifications(id),
    read_at_millis BIGINT NOT NULL DEFAULT (floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT),
    PRIMARY KEY (consumer_id, notification_id)
);

-- Admission persists both the message and its dispatch fact. No Telegram worker
-- or recipient is enabled by this migration; delivery requires an explicit connection.
CREATE TABLE ainbox.notification_outbox (
    notification_id BIGINT PRIMARY KEY REFERENCES ainbox.notifications(id),
    created_at_millis BIGINT NOT NULL DEFAULT (floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT)
);
