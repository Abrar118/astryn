-- Files made by container jobs: the bytes from before, for undo, and the
-- script behind a slide deck, so it can be rebuilt.
ALTER TABLE file_edits ADD COLUMN before_bytes BLOB;
ALTER TABLE file_edits ADD COLUMN after_fingerprint TEXT;
ALTER TABLE file_builds ADD COLUMN script TEXT;
