-- Existing snapshots remain unchanged; tombstones have no question until late active.
ALTER TABLE integration_items ADD COLUMN question TEXT
    CHECK (question IS NULL OR (
        notification_id IS NOT NULL AND source_ref IS NOT NULL
        AND json_valid(question) AND json_type(question) = 'object'
    ));
