CREATE TABLE assistant_triage (
    item_key TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    priority TEXT NOT NULL CHECK (priority IN ('urgent', 'today', 'later', 'ignore')),
    reason TEXT NOT NULL,
    suggested_action TEXT NOT NULL,
    model TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE assistant_labels (
    item_key TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    urgent INTEGER NOT NULL,
    model_priority TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE assistant_reminders (
    id INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    due_at TEXT NOT NULL,
    notified_at TEXT,
    done_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE assistant_memories (
    id INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE assistant_messages (
    id INTEGER PRIMARY KEY,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
    content TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE assistant_approvals (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    summary TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'running', 'done', 'failed', 'rejected')),
    result TEXT,
    created_at TEXT NOT NULL,
    decided_at TEXT
);

CREATE INDEX idx_assistant_approvals_status ON assistant_approvals (status);

CREATE TABLE assistant_briefs (
    day TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    by_model INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
