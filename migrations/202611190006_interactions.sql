CREATE TABLE ainbox.interactions (
 id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 origin TEXT NOT NULL,
 session_id TEXT NOT NULL,
 kind TEXT NOT NULL,
 request_id TEXT NOT NULL,
 payload TEXT NOT NULL,
 active BOOLEAN NOT NULL DEFAULT TRUE,
 message_id BIGINT,
 bot_id BIGINT,
 chat_id BIGINT,
 UNIQUE(origin,kind,request_id)
);
