-- The Files screen: folders the owner picked, the assistant's changes to the
-- files in them (so each can be undone), and notes on highlighted text.
CREATE TABLE file_folders (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    added_at TEXT NOT NULL
);

CREATE TABLE file_edits (
    id INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES file_folders(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    -- NULL when the change created the file.
    before TEXT,
    after TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'accepted', 'undone')),
    created_at TEXT NOT NULL
);
CREATE INDEX idx_file_edits_open ON file_edits(folder_id, path, status);

CREATE TABLE file_notes (
    id INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES file_folders(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    -- The page of a PDF; NULL for a text file.
    page INTEGER,
    quote TEXT NOT NULL,
    comment TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done')),
    created_at TEXT NOT NULL
);
CREATE INDEX idx_file_notes_file ON file_notes(folder_id, path);
