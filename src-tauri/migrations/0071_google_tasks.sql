-- Google Tasks cache. The task lists and tasks live at Google (the source of
-- truth); this is the offline copy plus the per-list incremental sync state.
-- Ids carry a `gt_` prefix so the webview can route them to this tracker; the
-- Tasks API ids are kept unprefixed in `google_id`.
CREATE TABLE google_task_lists (
  id             TEXT PRIMARY KEY,           -- "gt_" + list id
  google_id      TEXT NOT NULL,
  title          TEXT NOT NULL,
  position       INTEGER NOT NULL DEFAULT 0, -- the order Google lists them in
  synced_at      TEXT,                       -- RFC 3339; start of the last complete read (next updatedMin)
  full_synced_at TEXT                        -- RFC 3339; last complete read of every task
);

CREATE TABLE google_tasks (
  id           TEXT PRIMARY KEY,             -- "gt_" + task id
  google_id    TEXT NOT NULL,
  list_id      TEXT NOT NULL REFERENCES google_task_lists(id) ON DELETE CASCADE,
  parent_id    TEXT,                         -- "gt_" + parent task id (one level, same list)
  number       INTEGER NOT NULL,             -- display number: GT-<number>; assigned once, never reused
  title        TEXT NOT NULL,
  notes        TEXT,                         -- plain text
  completed    INTEGER NOT NULL DEFAULT 0,
  completed_at TEXT,                         -- RFC 3339
  due_date     TEXT,                         -- YYYY-MM-DD (Google keeps the date only)
  position     TEXT NOT NULL DEFAULT '',     -- Google's sort key among siblings
  web_link     TEXT,                         -- https Google link
  created_at   TEXT NOT NULL,                -- Google has no creation time: first seen
  updated_at   TEXT NOT NULL
);
CREATE INDEX idx_google_tasks_list ON google_tasks(list_id, position);
CREATE INDEX idx_google_tasks_due ON google_tasks(due_date);
