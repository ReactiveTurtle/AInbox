-- Only new explicit actions enqueue cleanup. Never backfill historical read/reply states.
CREATE TABLE ainbox.telegram_cleanup_requests (
    notification_id BIGINT PRIMARY KEY REFERENCES ainbox.notifications(id) ON DELETE CASCADE,
    reason TEXT NOT NULL CHECK (reason IN ('read', 'answered'))
);
