-- A tombstone may precede its notification. The first active payload is immutable.
CREATE TABLE integration_items (
    publisher_id INTEGER NOT NULL REFERENCES integrations(consumer_id),
    external_id TEXT NOT NULL,
    notification_id INTEGER UNIQUE REFERENCES notifications(id),
    source_ref TEXT,
    created_at_millis INTEGER NOT NULL,
    obsolete_at_millis INTEGER,
    obsolete_reason TEXT CHECK (obsolete_reason IN ('sourceContinued','sourceClosed','answeredElsewhere','replaced','withdrawn')),
    PRIMARY KEY (publisher_id, external_id),
    CHECK ((obsolete_at_millis IS NULL) = (obsolete_reason IS NULL)),
    CHECK (notification_id IS NOT NULL OR obsolete_at_millis IS NOT NULL),
    CHECK (notification_id IS NOT NULL OR source_ref IS NULL)
) STRICT;

-- SQLite cannot extend a CHECK constraint in place. Preserve all old admissions.
CREATE TABLE telegram_cleanup_requests_next (
    notification_id INTEGER PRIMARY KEY REFERENCES notifications(id) ON DELETE CASCADE,
    reason TEXT NOT NULL CHECK (reason IN ('read','answered','obsolete'))
) STRICT;
INSERT INTO telegram_cleanup_requests_next(notification_id,reason)
    SELECT notification_id,reason FROM telegram_cleanup_requests;
DROP TABLE telegram_cleanup_requests;
ALTER TABLE telegram_cleanup_requests_next RENAME TO telegram_cleanup_requests;
