CREATE TABLE IF NOT EXISTS notes (
    id BLOB NOT NULL UNIQUE CHECK (length(id) = 16),
    markdown TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    modified_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pinned_views (
    id INTEGER PRIMARY KEY,
    note_id BLOB NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    spec TEXT NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(markdown, content='notes', content_rowid='rowid');

CREATE TRIGGER IF NOT EXISTS notes_insert AFTER INSERT ON notes BEGIN
    INSERT INTO notes_fts(rowid, markdown) VALUES (new.rowid, new.markdown);
END;

CREATE TRIGGER IF NOT EXISTS notes_delete AFTER DELETE ON notes BEGIN
    INSERT INTO notes_fts(notes_fts, rowid, markdown) VALUES ('delete', old.rowid, old.markdown);
END;

CREATE TRIGGER IF NOT EXISTS notes_update AFTER UPDATE OF markdown ON notes BEGIN
    INSERT INTO notes_fts(notes_fts, rowid, markdown) VALUES ('delete', old.rowid, old.markdown);
    INSERT INTO notes_fts(rowid, markdown) VALUES (new.rowid, new.markdown);
END;
