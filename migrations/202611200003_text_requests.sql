CREATE TABLE ainbox.text_requests (
 notification_id BIGINT PRIMARY KEY REFERENCES ainbox.notifications(id),
 status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','answered','applied','rejected','cancelled')),
 reply_text TEXT, replied_at_millis BIGINT, reply_channel TEXT,
 resolved_at_millis BIGINT, resolution_message TEXT,
 CHECK ((reply_text IS NULL) = (replied_at_millis IS NULL)),
 CHECK ((reply_text IS NULL) = (reply_channel IS NULL)),
 CHECK (status NOT IN ('answered','applied','rejected') OR reply_text IS NOT NULL)
);
CREATE INDEX text_requests_answered ON ainbox.text_requests(notification_id) WHERE status='answered';
CREATE TABLE ainbox.text_telegram_delivery (
 request_id BIGINT REFERENCES ainbox.text_requests(notification_id), part INTEGER NOT NULL,
 bot_id BIGINT NOT NULL, chat_id BIGINT NOT NULL, token_ref TEXT NOT NULL,
 body TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sending','sent','unknown','skipped')),
 message_id BIGINT, rendered_status TEXT,
 PRIMARY KEY(request_id,part), UNIQUE(bot_id,chat_id,message_id)
);
