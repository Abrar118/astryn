CREATE TABLE phone_sessions (
    id INTEGER PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_used_at TEXT NOT NULL
);

CREATE TABLE phone_push (
    session_id INTEGER PRIMARY KEY REFERENCES phone_sessions(id) ON DELETE CASCADE,
    endpoint TEXT NOT NULL
);
