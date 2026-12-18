CREATE TABLE notes (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    markdown TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (typeof(revision) = 'integer' AND revision >= 0),
    created_at_ms INTEGER NOT NULL CHECK (typeof(created_at_ms) = 'integer'),
    modified_at_ms INTEGER NOT NULL CHECK (typeof(modified_at_ms) = 'integer'),
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    -- An explicit key keeps FTS references stable across VACUUM.
    fts_id INTEGER NOT NULL UNIQUE
);

CREATE INDEX notes_recent ON notes(modified_at_ms DESC, revision DESC, fts_id DESC) WHERE deleted = 0;

CREATE TABLE pinned_views (
    id TEXT PRIMARY KEY NOT NULL,
    source_note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    spec_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (typeof(created_at_ms) = 'integer'),
    modified_at_ms INTEGER NOT NULL CHECK (typeof(modified_at_ms) = 'integer')
);

CREATE INDEX pinned_views_source ON pinned_views(source_note_id, created_at_ms, id);

CREATE TABLE note_edges (
    dependent_id TEXT NOT NULL REFERENCES notes(id),
    dependency_id TEXT NOT NULL REFERENCES notes(id),
    PRIMARY KEY (dependent_id, dependency_id)
);

CREATE TABLE app_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value_json TEXT NOT NULL CHECK (json_valid(value_json))
);

CREATE VIRTUAL TABLE notes_fts USING fts5(title, markdown);

CREATE TRIGGER notes_insert AFTER INSERT ON notes WHEN new.deleted = 0 BEGIN
    INSERT INTO notes_fts(rowid, title, markdown) VALUES (new.fts_id, new.title, new.markdown);
END;

CREATE TRIGGER notes_delete AFTER DELETE ON notes WHEN old.deleted = 0 BEGIN
    DELETE FROM notes_fts WHERE rowid = old.fts_id;
END;

CREATE TRIGGER notes_update AFTER UPDATE OF title, markdown, deleted ON notes
WHEN old.title <> new.title OR old.markdown <> new.markdown OR old.deleted <> new.deleted BEGIN
    DELETE FROM notes_fts WHERE rowid = old.fts_id AND old.deleted = 0;
    INSERT INTO notes_fts(rowid, title, markdown)
        SELECT new.fts_id, new.title, new.markdown WHERE new.deleted = 0;
END;
