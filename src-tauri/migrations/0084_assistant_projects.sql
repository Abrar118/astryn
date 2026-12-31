CREATE TABLE assistant_projects (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  path TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL
);

CREATE TABLE assistant_sessions (
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL,
  project_name TEXT NOT NULL,
  tool TEXT NOT NULL,
  prompt TEXT NOT NULL,
  pid INTEGER,
  status TEXT NOT NULL,
  exit_code INTEGER,
  started_at TEXT NOT NULL,
  ended_at TEXT
);
