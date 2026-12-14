-- Staged PNGs are sent only by the completion delivery owning their explicit reference.
ALTER TABLE ainbox.telegram_screenshots DROP CONSTRAINT telegram_screenshots_state_check;
ALTER TABLE ainbox.telegram_screenshots ADD CONSTRAINT telegram_screenshots_state_check
    CHECK (state IN ('staged','pending','sending','sent','failed','unknown','cancelled'));
ALTER TABLE ainbox.telegram_screenshots
    ADD COLUMN opencode_origin TEXT,
    ADD COLUMN session_id TEXT,
    ADD COLUMN notification_id BIGINT REFERENCES ainbox.notifications(id),
    ADD CONSTRAINT telegram_screenshots_source CHECK (
        (opencode_origin IS NULL AND session_id IS NULL AND notification_id IS NULL AND state <> 'staged')
        OR (opencode_origin IS NOT NULL AND session_id IS NOT NULL)
    );
ALTER TABLE ainbox.telegram_delivery
    ADD COLUMN screenshot_request_id TEXT UNIQUE REFERENCES ainbox.telegram_screenshots(request_id);
