CREATE TABLE ainbox.session_context (
 origin TEXT NOT NULL,
 session_id TEXT NOT NULL,
 title TEXT NOT NULL,
 directory TEXT NOT NULL,
 agent TEXT NOT NULL,
 PRIMARY KEY(origin,session_id)
);
CREATE TABLE ainbox.replies (
 bot_id BIGINT NOT NULL,
 update_id BIGINT NOT NULL,
 message_id TEXT NOT NULL,
 session_id TEXT NOT NULL,
 origin TEXT NOT NULL,
 body TEXT NOT NULL,
 state TEXT NOT NULL,
 PRIMARY KEY(bot_id,update_id)
);
