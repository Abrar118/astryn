-- Gmail unread inbox cache (read-only metadata: sender, subject, snippet,
-- labels). No message bodies are stored. The incremental-sync history id and
-- the sync time live in `settings`.
CREATE TABLE gmail_messages (
  id         TEXT PRIMARY KEY,          -- Gmail message id
  thread_id  TEXT NOT NULL,
  from_name  TEXT,
  from_addr  TEXT,
  subject    TEXT NOT NULL,
  snippet    TEXT NOT NULL,             -- plain text, entities decoded
  date_ms    INTEGER NOT NULL,          -- internalDate (epoch ms)
  category   TEXT NOT NULL,             -- primary | updates | promotions | social | forums
  important  INTEGER NOT NULL,          -- IMPORTANT label
  starred    INTEGER NOT NULL           -- STARRED label
);
CREATE INDEX idx_gmail_messages_thread ON gmail_messages(thread_id);
CREATE INDEX idx_gmail_messages_date ON gmail_messages(date_ms DESC);
