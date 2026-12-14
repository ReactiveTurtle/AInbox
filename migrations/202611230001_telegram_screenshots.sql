CREATE TABLE ainbox.telegram_screenshots (
    request_id TEXT PRIMARY KEY,
    revision TEXT NOT NULL,
    bot_id BIGINT NOT NULL,
    chat_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    token_ref TEXT NOT NULL,
    png BYTEA NOT NULL CHECK (octet_length(png) BETWEEN 45 AND 8388608),
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','sending','sent','failed','unknown','cancelled')),
    message_id BIGINT,
    created_at_millis BIGINT NOT NULL DEFAULT (floor(extract(epoch FROM clock_timestamp()) * 1000)::BIGINT),
    CHECK (state <> 'sent' OR (message_id IS NOT NULL AND message_id > 0))
);
CREATE INDEX telegram_screenshots_pending ON ainbox.telegram_screenshots(created_at_millis,request_id) WHERE state='pending';
