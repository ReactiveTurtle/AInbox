CREATE TABLE ainbox.choice_requests (
    notification_id BIGINT PRIMARY KEY REFERENCES ainbox.notifications(id),
    options TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','answered','applied','rejected','cancelled')),
    selected_option_id TEXT,
    reply_comment TEXT,
    replied_at_millis BIGINT,
    reply_channel TEXT,
    resolved_at_millis BIGINT,
    resolution_message TEXT,
    CHECK ((selected_option_id IS NULL) = (replied_at_millis IS NULL)),
    CHECK ((selected_option_id IS NULL) = (reply_channel IS NULL)),
    CHECK (status NOT IN ('answered','applied','rejected') OR selected_option_id IS NOT NULL),
    CHECK (status NOT IN ('applied','rejected') OR resolved_at_millis IS NOT NULL)
);
CREATE INDEX choice_requests_pending ON ainbox.choice_requests (notification_id) WHERE status='answered';
