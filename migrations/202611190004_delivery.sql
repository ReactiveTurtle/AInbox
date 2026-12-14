CREATE TABLE ainbox.telegram_delivery (
 id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 notification_id BIGINT REFERENCES ainbox.notifications(id),
 part INTEGER NOT NULL,
 bot_id BIGINT NOT NULL,
 token_ref TEXT NOT NULL,
 chat_id BIGINT NOT NULL,
 body TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','sending','sent','unknown','removed','blocked')),
 message_id BIGINT,
 next_attempt BIGINT NOT NULL DEFAULT 0,
 UNIQUE(notification_id,part)
);
