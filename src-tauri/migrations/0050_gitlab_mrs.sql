-- GitLab merge request cache (module `gitlab`, read through the `glab` CLI).
-- Column-for-column the same shape as github_prs / bitbucket_prs so the
-- provider-neutral cache code (db/code_host.rs) serves all three. An MR may
-- appear in several scopes. `repo` is the full project path and may contain
-- nested groups ("group/subgroup/project").
CREATE TABLE gitlab_mrs (
  id                TEXT NOT NULL,     -- "group/subgroup/project#iid"
  bucket            TEXT NOT NULL,     -- mine | needs_review | repo:<lowercase project path>
  repo              TEXT NOT NULL,     -- project path_with_namespace
  number            INTEGER NOT NULL,  -- merge request iid (unique within the project)
  title             TEXT,
  draft             INTEGER,
  mergeable         TEXT,              -- mergeable | conflicting | unknown
  ci_status         TEXT,              -- success | failure | pending | none
  review_decision   TEXT,              -- approved | review_required | NULL
  author_login      TEXT,
  author_avatar     TEXT,
  comment_count     INTEGER,
  branch            TEXT,              -- source branch
  base_branch       TEXT,              -- target branch
  url               TEXT,
  linear_identifier TEXT,
  updated_at        TEXT,
  synced_at         TEXT NOT NULL,
  merged_at         TEXT,
  additions         INTEGER,
  deletions         INTEGER,
  changed_files     INTEGER,
  reviewers         TEXT,              -- JSON array of { login, avatar, state }
  PRIMARY KEY (id, bucket)
);
CREATE INDEX idx_gitlab_mrs_bucket ON gitlab_mrs(bucket);
CREATE INDEX idx_gitlab_mrs_linear_identifier ON gitlab_mrs(linear_identifier);

CREATE TABLE gitlab_sync_meta (
  bucket         TEXT PRIMARY KEY,
  fetched_count  INTEGER NOT NULL,
  truncated      INTEGER NOT NULL,
  last_synced_at TEXT
);
