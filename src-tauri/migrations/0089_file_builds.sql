-- PDFs Astryn built, so it only replaces those without asking.
CREATE TABLE file_builds (
    folder_id INTEGER NOT NULL REFERENCES file_folders(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    PRIMARY KEY (folder_id, path)
);
