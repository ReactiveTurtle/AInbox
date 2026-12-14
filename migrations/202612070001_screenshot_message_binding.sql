-- Existing standalone and text-reference records stay unanchored. Never infer
-- an execution from a session or change the identity of a previously staged PNG.
ALTER TABLE ainbox.telegram_screenshots
    ADD COLUMN anchor_message_id TEXT,
    ADD CONSTRAINT telegram_screenshots_anchor_source CHECK (
        anchor_message_id IS NULL OR (
            opencode_origin IS NOT NULL AND octet_length(opencode_origin) BETWEEN 1 AND 2048
            AND session_id IS NOT NULL AND length(session_id) BETWEEN 5 AND 128
            AND session_id ~ '^ses_[A-Za-z0-9_-]+$'
            AND length(anchor_message_id) BETWEEN 5 AND 128
            AND anchor_message_id ~ '^msg_[A-Za-z0-9_-]+$'
        )
    );
