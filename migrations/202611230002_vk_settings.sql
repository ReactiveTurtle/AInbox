-- Independent channel settings only. No delivery worker or recipient is enabled.
CREATE TABLE ainbox.vk_settings (
    id INTEGER PRIMARY KEY CHECK (id=1),
    generation BIGINT NOT NULL DEFAULT 0,
    payload JSONB NOT NULL DEFAULT '{}'::jsonb
);
INSERT INTO ainbox.vk_settings(id) VALUES (1);
