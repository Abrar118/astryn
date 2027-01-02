-- Inbox sorting into three Gmail labels. `labels` holds a message's own labels,
-- so a label the owner changed can be noticed.
ALTER TABLE gmail_messages ADD COLUMN labels TEXT NOT NULL DEFAULT '';

CREATE TABLE mail_sort_accounts (
    account_id      TEXT PRIMARY KEY REFERENCES google_accounts(id) ON DELETE CASCADE,
    personal_label  TEXT NOT NULL,
    important_label TEXT NOT NULL,
    waiting_label   TEXT NOT NULL,
    cleanup_done    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE mail_sort (
    account_id TEXT NOT NULL REFERENCES google_accounts(id) ON DELETE CASCADE,
    thread_id  TEXT NOT NULL,
    sender     TEXT NOT NULL,
    subject    TEXT NOT NULL,
    -- 'none' when the model gave no usable answer.
    tag        TEXT NOT NULL CHECK (tag IN ('personal', 'important', 'can_wait', 'none')),
    decided_by TEXT NOT NULL CHECK (decided_by IN ('qwen', 'rule', 'owner')),
    applied    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, thread_id)
);

CREATE TABLE mail_corrections (
    id         INTEGER PRIMARY KEY,
    sender     TEXT NOT NULL,
    subject    TEXT NOT NULL,
    tag        TEXT NOT NULL CHECK (tag IN ('personal', 'important', 'can_wait')),
    created_at TEXT NOT NULL
);
CREATE INDEX idx_mail_corrections_sender ON mail_corrections(sender);
