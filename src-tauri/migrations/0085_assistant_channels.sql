CREATE TABLE assistant_channels (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  purpose TEXT NOT NULL DEFAULT '',
  read_message_id INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
ALTER TABLE assistant_messages ADD COLUMN channel_id INTEGER NOT NULL DEFAULT 1;
CREATE INDEX idx_assistant_messages_channel ON assistant_messages(channel_id, id);
INSERT INTO assistant_channels (id, name, read_message_id, created_at)
VALUES (1, 'Main', COALESCE((SELECT MAX(id) FROM assistant_messages), 0), '1970-01-01T00:00:00Z');
