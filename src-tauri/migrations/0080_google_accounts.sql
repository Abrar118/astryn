-- Multiple Google accounts: per-account identity, granted scopes, assigned
-- services, sync state, and account-scoped caches (Gmail, Calendar, Drive).
-- An existing signed-in install (settings key `google_scopes`) is migrated to
-- account id `default` with all five services so no user choice or cached data
-- is lost.

CREATE TABLE google_accounts (
    id         TEXT PRIMARY KEY,
    email      TEXT,
    scopes     TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE google_account_services (
    account_id TEXT NOT NULL REFERENCES google_accounts(id) ON DELETE CASCADE,
    module     TEXT NOT NULL,
    PRIMARY KEY (account_id, module)
);

CREATE TABLE google_account_sync (
    account_id TEXT NOT NULL REFERENCES google_accounts(id) ON DELETE CASCADE,
    key        TEXT NOT NULL,
    value      TEXT NOT NULL,
    PRIMARY KEY (account_id, key)
);

-- Migrate an existing single-account install to account `default`.
INSERT INTO google_accounts (id, email, scopes, created_at)
SELECT
    'default',
    NULLIF((SELECT value FROM settings WHERE key = 'google_email'), ''),
    value,
    strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM settings
WHERE key = 'google_scopes';

INSERT INTO google_account_services (account_id, module)
SELECT 'default', module
FROM (
    SELECT 'gmail' AS module
    UNION ALL SELECT 'google-calendar'
    UNION ALL SELECT 'google-drive'
    UNION ALL SELECT 'google-chat'
    UNION ALL SELECT 'google-tasks'
)
WHERE EXISTS (SELECT 1 FROM google_accounts WHERE id = 'default');

-- Move per-account sync state off global settings keys.
INSERT INTO google_account_sync (account_id, key, value)
SELECT 'default', key, value
FROM settings
WHERE key IN (
    'gmail_history_id',
    'gmail_synced_at',
    'google_calendar_synced_at',
    'google_chat_user_id',
    'google_chat_synced_at',
    'google_tasks_synced_at'
)
  AND EXISTS (SELECT 1 FROM google_accounts WHERE id = 'default');

DELETE FROM settings
WHERE key IN (
    'google_email',
    'google_scopes',
    'gmail_history_id',
    'gmail_synced_at',
    'google_calendar_synced_at',
    'google_chat_user_id',
    'google_chat_synced_at',
    'google_tasks_synced_at'
);

-- Rebuild gmail_messages with account_id in the primary key.
CREATE TABLE gmail_messages_new (
    account_id TEXT NOT NULL REFERENCES google_accounts(id) ON DELETE CASCADE,
    id         TEXT NOT NULL,
    thread_id  TEXT NOT NULL,
    from_name  TEXT,
    from_addr  TEXT,
    subject    TEXT NOT NULL,
    snippet    TEXT NOT NULL,
    date_ms    INTEGER NOT NULL,
    category   TEXT NOT NULL,
    important  INTEGER NOT NULL DEFAULT 0,
    starred    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, id)
);

INSERT INTO gmail_messages_new (
    account_id, id, thread_id, from_name, from_addr, subject, snippet, date_ms,
    category, important, starred
)
SELECT
    'default', id, thread_id, from_name, from_addr, subject, snippet, date_ms,
    category, important, starred
FROM gmail_messages
WHERE EXISTS (SELECT 1 FROM google_accounts WHERE id = 'default');

DROP TABLE gmail_messages;
ALTER TABLE gmail_messages_new RENAME TO gmail_messages;
CREATE INDEX idx_gmail_messages_date ON gmail_messages(date_ms DESC);
CREATE INDEX idx_gmail_messages_account_thread ON gmail_messages(account_id, thread_id);

-- Rebuild google_calendars and google_events with account_id in primary and foreign keys.
CREATE TABLE google_calendars_new (
    account_id     TEXT NOT NULL REFERENCES google_accounts(id) ON DELETE CASCADE,
    id             TEXT NOT NULL,
    name           TEXT NOT NULL,
    color          TEXT,
    is_primary     INTEGER NOT NULL DEFAULT 0,
    access_role    TEXT,
    selected       INTEGER NOT NULL DEFAULT 0,
    sync_token     TEXT,
    full_synced_at TEXT,
    PRIMARY KEY (account_id, id)
);

INSERT INTO google_calendars_new (
    account_id, id, name, color, is_primary, access_role, selected, sync_token, full_synced_at
)
SELECT
    'default', id, name, color, is_primary, access_role, selected, sync_token, full_synced_at
FROM google_calendars
WHERE EXISTS (SELECT 1 FROM google_accounts WHERE id = 'default');

CREATE TABLE google_events_tmp (
    account_id     TEXT NOT NULL,
    calendar_id    TEXT NOT NULL,
    id             TEXT NOT NULL,
    title          TEXT NOT NULL,
    description    TEXT,
    location       TEXT,
    html_link      TEXT,
    meet_link      TEXT,
    all_day        INTEGER NOT NULL DEFAULT 0,
    start_at       TEXT NOT NULL,
    end_at         TEXT NOT NULL,
    start_day      TEXT NOT NULL,
    end_day        TEXT NOT NULL,
    attendee_count INTEGER NOT NULL DEFAULT 0
);

INSERT INTO google_events_tmp (
    account_id, calendar_id, id, title, description, location, html_link, meet_link,
    all_day, start_at, end_at, start_day, end_day, attendee_count
)
SELECT
    'default', calendar_id, id, title, description, location, html_link, meet_link,
    all_day, start_at, end_at, start_day, end_day, attendee_count
FROM google_events
WHERE EXISTS (SELECT 1 FROM google_accounts WHERE id = 'default');

DROP TABLE google_events;
DROP TABLE google_calendars;
ALTER TABLE google_calendars_new RENAME TO google_calendars;

CREATE TABLE google_events (
    account_id     TEXT NOT NULL,
    calendar_id    TEXT NOT NULL,
    id             TEXT NOT NULL,
    title          TEXT NOT NULL,
    description    TEXT,
    location       TEXT,
    html_link      TEXT,
    meet_link      TEXT,
    all_day        INTEGER NOT NULL DEFAULT 0,
    start_at       TEXT NOT NULL,
    end_at         TEXT NOT NULL,
    start_day      TEXT NOT NULL,
    end_day        TEXT NOT NULL,
    attendee_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, calendar_id, id),
    FOREIGN KEY (account_id, calendar_id) REFERENCES google_calendars(account_id, id) ON DELETE CASCADE
);

INSERT INTO google_events (
    account_id, calendar_id, id, title, description, location, html_link, meet_link,
    all_day, start_at, end_at, start_day, end_day, attendee_count
)
SELECT
    account_id, calendar_id, id, title, description, location, html_link, meet_link,
    all_day, start_at, end_at, start_day, end_day, attendee_count
FROM google_events_tmp;

DROP TABLE google_events_tmp;
CREATE INDEX idx_google_events_days ON google_events(start_day, end_day);
CREATE INDEX idx_google_events_account_cal ON google_events(account_id, calendar_id);

-- Drive sources remember which Google account owns them.
ALTER TABLE docs_sources ADD COLUMN google_account_id TEXT REFERENCES google_accounts(id) ON DELETE SET NULL;

UPDATE docs_sources
SET google_account_id = 'default'
WHERE kind = 'gdrive'
  AND EXISTS (SELECT 1 FROM google_accounts WHERE id = 'default');
