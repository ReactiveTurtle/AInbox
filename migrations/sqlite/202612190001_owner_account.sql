CREATE TABLE owner_account (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    login TEXT NOT NULL,
    password_phc TEXT NOT NULL,
    created_at_millis INTEGER NOT NULL
);
