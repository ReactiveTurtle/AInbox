ALTER TABLE notifications ADD COLUMN superseded_at_millis INTEGER;
ALTER TABLE notifications ADD COLUMN opencode_origin TEXT;
ALTER TABLE notifications ADD COLUMN completion_idle_id TEXT;
ALTER TABLE notifications ADD COLUMN completion_message_id TEXT CHECK (
    (opencode_origin IS NULL AND completion_idle_id IS NULL AND completion_message_id IS NULL)
    OR (opencode_origin IS NOT NULL AND session_id IS NOT NULL AND completion_idle_id IS NOT NULL AND completion_message_id IS NOT NULL)
);
ALTER TABLE notification_outbox ADD COLUMN cancelled_at_millis INTEGER;

CREATE TABLE choice_requests (
    notification_id INTEGER PRIMARY KEY REFERENCES notifications(id),
    options TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','answered','applied','rejected','cancelled')),
    selected_option_id TEXT,
    reply_comment TEXT,
    replied_at_millis INTEGER,
    reply_channel TEXT,
    resolved_at_millis INTEGER,
    resolution_message TEXT,
    CHECK ((selected_option_id IS NULL) = (replied_at_millis IS NULL)),
    CHECK ((selected_option_id IS NULL) = (reply_channel IS NULL)),
    CHECK (status NOT IN ('answered','applied','rejected') OR selected_option_id IS NOT NULL),
    CHECK (status NOT IN ('applied','rejected') OR resolved_at_millis IS NOT NULL)
) STRICT;
CREATE INDEX choice_requests_answered ON choice_requests(notification_id) WHERE status='answered';

CREATE TABLE text_requests (
    notification_id INTEGER PRIMARY KEY REFERENCES notifications(id),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','answered','applied','rejected','cancelled')),
    reply_text TEXT,
    replied_at_millis INTEGER,
    reply_channel TEXT,
    resolved_at_millis INTEGER,
    resolution_message TEXT,
    CHECK ((reply_text IS NULL) = (replied_at_millis IS NULL)),
    CHECK ((reply_text IS NULL) = (reply_channel IS NULL)),
    CHECK (status NOT IN ('answered','applied','rejected') OR reply_text IS NOT NULL)
) STRICT;
CREATE INDEX text_requests_answered ON text_requests(notification_id) WHERE status='answered';

-- Preserve cleanup admission in the same commit as a new explicit action.
-- Delivery/worker migration is separate; do not backfill old read/answered state.
CREATE TABLE telegram_cleanup_requests (
    notification_id INTEGER PRIMARY KEY REFERENCES notifications(id) ON DELETE CASCADE,
    reason TEXT NOT NULL CHECK (reason IN ('read','answered'))
) STRICT;
