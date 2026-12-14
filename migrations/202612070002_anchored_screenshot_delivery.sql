ALTER TABLE ainbox.telegram_screenshots ADD COLUMN failure_reason TEXT;
CREATE INDEX telegram_screenshots_unresolved_anchor
    ON ainbox.telegram_screenshots(opencode_origin,session_id,created_at_millis,request_id)
    WHERE anchor_message_id IS NOT NULL AND state='staged' AND notification_id IS NULL;
