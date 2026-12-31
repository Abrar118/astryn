-- Gmail keeps the last 30 days of inbox and sent mail with its text. Rows that
-- already exist are unread inbox mail.
ALTER TABLE gmail_messages ADD COLUMN to_addrs TEXT NOT NULL DEFAULT '';  -- lowercase, comma separated
ALTER TABLE gmail_messages ADD COLUMN cc_addrs TEXT NOT NULL DEFAULT '';
ALTER TABLE gmail_messages ADD COLUMN body_text TEXT;
ALTER TABLE gmail_messages ADD COLUMN unread INTEGER NOT NULL DEFAULT 1;
ALTER TABLE gmail_messages ADD COLUMN in_inbox INTEGER NOT NULL DEFAULT 1;
ALTER TABLE gmail_messages ADD COLUMN sent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE gmail_messages ADD COLUMN list_mail INTEGER NOT NULL DEFAULT 0;  -- List-Id or List-Unsubscribe
ALTER TABLE gmail_messages ADD COLUMN rfc_message_id TEXT;

-- Without a history id the next sync of each account is a full read. Cached
-- mail stays until that read succeeds.
DELETE FROM google_account_sync WHERE key = 'gmail_history_id';
