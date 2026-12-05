-- Jira Cloud cache (read-only tracker). Ids are prefixed `jr_` so the
-- frontend can route a task to its tracker; columns mirror the neutral Issue
-- read-shape (team = Jira project, cycle = sprint) so list queries reuse it.
CREATE TABLE jira_issues (
  id            TEXT PRIMARY KEY,
  identifier    TEXT NOT NULL,
  title         TEXT NOT NULL,
  description   TEXT,
  due_date      TEXT,
  priority      INTEGER NOT NULL DEFAULT 0,
  url           TEXT NOT NULL,
  state_id      TEXT,
  state_name    TEXT,
  state_type    TEXT NOT NULL DEFAULT 'unstarted',
  state_color   TEXT NOT NULL DEFAULT '',
  assignee_id   TEXT,
  assignee_name TEXT,
  team_id       TEXT,
  team_key      TEXT,
  parent_id     TEXT,
  parent_key    TEXT,
  parent_title  TEXT,
  cycle_name    TEXT,
  cycle_number  INTEGER,
  link_count    INTEGER NOT NULL DEFAULT 0,
  issue_type    TEXT,
  reporter_name TEXT,
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL,
  completed_at  TEXT
);
CREATE INDEX idx_jira_issues_due ON jira_issues(due_date);
CREATE INDEX idx_jira_issues_team ON jira_issues(team_id);
CREATE INDEX idx_jira_issues_parent ON jira_issues(parent_id);

CREATE TABLE jira_labels (
  issue_id TEXT NOT NULL,
  name     TEXT NOT NULL,
  PRIMARY KEY (issue_id, name)
);

-- Issue links from the owning issue's side (`blocks`, `blocked_by`, `related`, `duplicate`).
CREATE TABLE jira_relations (
  issue_id           TEXT NOT NULL,
  type               TEXT NOT NULL,
  related_id         TEXT NOT NULL,
  related_identifier TEXT,
  related_title      TEXT,
  related_state_name TEXT,
  related_state_type TEXT,
  PRIMARY KEY (issue_id, type, related_id)
);

-- Comments cached by the detail fetch (bodies already converted to Markdown).
CREATE TABLE jira_comments (
  id         TEXT PRIMARY KEY,
  issue_id   TEXT NOT NULL,
  author     TEXT,
  body       TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT
);
CREATE INDEX idx_jira_comments_issue ON jira_comments(issue_id);
