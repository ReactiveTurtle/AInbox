ALTER TABLE integrations ADD COLUMN child_sessions_enabled_since_millis INTEGER
    CHECK (child_sessions_enabled_since_millis IS NULL OR
        (typeof(child_sessions_enabled_since_millis) = 'integer' AND
         child_sessions_enabled_since_millis BETWEEN 1 AND 9007199254740991));
ALTER TABLE integrations ADD COLUMN notification_policy_revision INTEGER NOT NULL DEFAULT 0
    CHECK (typeof(notification_policy_revision) = 'integer' AND notification_policy_revision >= 0);
