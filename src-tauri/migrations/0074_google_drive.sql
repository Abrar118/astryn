-- Google Drive docs sources. Each picked folder (or shared drive) is a
-- `docs_sources` row of kind 'gdrive' (location = "folder/<id>" or "drive/<id>");
-- its documents are exported into `docs_files` like any other source. This table
-- remembers, per Drive file, which revision was exported and where it opens, so a
-- refresh only re-exports files whose modifiedTime/version moved.
CREATE TABLE google_drive_files (
  source_id     TEXT NOT NULL,
  file_id       TEXT NOT NULL,         -- Drive file id
  path          TEXT NOT NULL,         -- the file's docs_files path (folder id chain)
  modified_time TEXT NOT NULL,         -- Drive modifiedTime at export
  version       TEXT NOT NULL,         -- Drive version at export ('' when absent)
  web_view_link TEXT,                  -- https *.google.com link, "Open in Google Docs"
  PRIMARY KEY (source_id, file_id)
);
CREATE INDEX idx_google_drive_files_path ON google_drive_files(source_id, path);
