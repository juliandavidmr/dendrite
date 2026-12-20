CREATE TABLE folders (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    parent_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL CHECK (typeof(created_at_ms) = 'integer'),
    modified_at_ms INTEGER NOT NULL CHECK (typeof(modified_at_ms) = 'integer')
);

CREATE INDEX folders_parent ON folders(parent_id, sort_order, name, id);

CREATE TABLE notes (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    markdown TEXT NOT NULL,
    blocks_json TEXT,
    folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
    parent_note_id TEXT REFERENCES notes(id) ON DELETE SET NULL,
    revision INTEGER NOT NULL CHECK (typeof(revision) = 'integer' AND revision >= 0),
    created_at_ms INTEGER NOT NULL CHECK (typeof(created_at_ms) = 'integer'),
    modified_at_ms INTEGER NOT NULL CHECK (typeof(modified_at_ms) = 'integer'),
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    -- An explicit key keeps FTS references stable across VACUUM.
    fts_id INTEGER NOT NULL UNIQUE
);

CREATE INDEX notes_recent ON notes(modified_at_ms DESC, revision DESC, fts_id DESC) WHERE deleted = 0;
CREATE INDEX notes_hierarchy ON notes(folder_id, parent_note_id) WHERE deleted = 0;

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

CREATE TABLE note_ai_cache (
    note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    source_markdown TEXT NOT NULL,
    analysis_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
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

CREATE TABLE assets (
    hash TEXT PRIMARY KEY NOT NULL CHECK (length(hash) = 64),
    format TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    byte_len INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    created_at_ms INTEGER NOT NULL
);

-- Context engine caches.
CREATE TABLE entity_facts (
    entity_key TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL,
    facts_json TEXT NOT NULL,
    fetched_at_ms INTEGER NOT NULL
);

CREATE TABLE notifications (
    id TEXT PRIMARY KEY NOT NULL,
    json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
