-- Google Chat catch-up cache (read-only). Unread state only; the signed-in
-- user's Chat id and the sync time live in `settings`. The Google account
-- itself (client, tokens) is shared with the other Google modules.
CREATE TABLE google_chat_spaces (
  id                TEXT PRIMARY KEY,   -- space id (the part after "spaces/")
  kind              TEXT NOT NULL,      -- channel (space) | group_dm | dm
  name              TEXT,
  unread_count      INTEGER NOT NULL,   -- unread messages from others, thread replies excluded
  has_mention       INTEGER NOT NULL,   -- bool: an unread message @mentions the viewer
  latest_at         TEXT,               -- createTime of the newest unread message
  latest_message_id TEXT,
  latest_snippet    TEXT,
  synced_at         TEXT NOT NULL
);

-- Unread message bodies (plain text) for the in-app reader and Mentions.
CREATE TABLE google_chat_messages (
  space_id   TEXT NOT NULL,
  id         TEXT NOT NULL,             -- last segment of the message name
  thread_id  TEXT,
  user_id    TEXT,                      -- "users/{id}"
  user_name  TEXT,
  text       TEXT,
  is_mention INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (space_id, id)
);
CREATE INDEX idx_google_chat_msg_mention ON google_chat_messages(is_mention);

-- Threads the viewer took part in that have replies after their read marker.
CREATE TABLE google_chat_threads (
  space_id          TEXT NOT NULL,
  thread_id         TEXT NOT NULL,
  unread_replies    INTEGER NOT NULL,
  has_mention       INTEGER NOT NULL,
  latest_at         TEXT NOT NULL,
  latest_message_id TEXT NOT NULL,
  PRIMARY KEY (space_id, thread_id)
);
