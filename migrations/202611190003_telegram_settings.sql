-- Connections module owns this row; bot secrets are only references into the OS store.
CREATE TABLE ainbox.telegram_settings (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    generation BIGINT NOT NULL DEFAULT 0,
    payload JSONB NOT NULL
);
INSERT INTO ainbox.telegram_settings (id, payload) VALUES (1, '{}');
