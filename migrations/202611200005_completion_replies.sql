CREATE TABLE ainbox.completion_replies (
 notification_id BIGINT PRIMARY KEY REFERENCES ainbox.notifications(id),
 native_message_id TEXT NOT NULL UNIQUE,
 body TEXT NOT NULL,
 channel TEXT NOT NULL,
 consumer_id BIGINT REFERENCES ainbox.consumers(id),
 state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sent'))
);
