ALTER TABLE ainbox.notifications
    ADD COLUMN superseded_at_millis BIGINT,
    ADD COLUMN opencode_origin TEXT,
    ADD COLUMN completion_idle_id TEXT,
    ADD COLUMN completion_message_id TEXT,
    ADD CONSTRAINT completion_identity CHECK (
        (opencode_origin IS NULL AND completion_idle_id IS NULL AND completion_message_id IS NULL)
        OR (opencode_origin IS NOT NULL AND session_id IS NOT NULL AND completion_idle_id IS NOT NULL AND completion_message_id IS NOT NULL)
    );

ALTER TABLE ainbox.notification_outbox ADD COLUMN cancelled_at_millis BIGINT;

CREATE TABLE ainbox.opencode_observations (
    publisher_id BIGINT NOT NULL REFERENCES ainbox.consumers(id),
    origin TEXT NOT NULL,
    session_id TEXT NOT NULL,
    revision BIGINT NOT NULL,
    created_by_todograph BOOLEAN NOT NULL,
    PRIMARY KEY (publisher_id, origin, session_id)
);
