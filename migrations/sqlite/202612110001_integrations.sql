CREATE TABLE integrations (
    consumer_id INTEGER PRIMARY KEY REFERENCES consumers(id),
    api_base_url TEXT NOT NULL,
    created_at_millis INTEGER NOT NULL
) STRICT;
