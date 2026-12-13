-- Jira board layout + assignee avatars.
--
-- jira_statuses: every workflow status of a picked project (so empty ones still
-- show) with the board column it sits in and that column's position. Without a
-- board each status is its own column, ordered by status category.
CREATE TABLE jira_statuses (
  team_key    TEXT NOT NULL,
  status_id   TEXT NOT NULL,
  name        TEXT NOT NULL,
  state_type  TEXT NOT NULL,
  column_name TEXT NOT NULL,
  column_rank INTEGER NOT NULL,
  PRIMARY KEY (team_key, status_id)
);

ALTER TABLE jira_issues ADD COLUMN assignee_avatar TEXT;

-- Cached rows predate the avatar column and an incremental sync would never
-- refetch them: drop the cursor so the next sync is a full one.
DELETE FROM settings WHERE key = 'jira_sync_cursor';
