use notes_domain::{NoteId, ViewSpec};
use rusqlite::{Connection, TransactionBehavior};

use crate::{StoreError, persist_view};

const NOTE_AI_CACHE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS note_ai_cache (
    note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    source_markdown TEXT NOT NULL,
    analysis_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
";

const FOLDERS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS folders (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    parent_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL CHECK (typeof(created_at_ms) = 'integer'),
    modified_at_ms INTEGER NOT NULL CHECK (typeof(modified_at_ms) = 'integer')
);
CREATE INDEX IF NOT EXISTS folders_parent ON folders(parent_id, sort_order, name, id);
";

/// Context engine caches: idempotent, so every schema version gets them without a bump.
const CONTEXT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS entity_facts (
    entity_key TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL,
    facts_json TEXT NOT NULL,
    fetched_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS notifications (
    id TEXT PRIMARY KEY NOT NULL,
    json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
";

fn column_exists(tx: &Connection, table: &str, column: &str) -> Result<bool, StoreError> {
    let mut stmt = tx.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn migrate_v1_to_v2(tx: &Connection) -> Result<(), StoreError> {
    tx.execute_batch(NOTE_AI_CACHE_SCHEMA)?;
    tx.execute_batch(FOLDERS_SCHEMA)?;
    if !column_exists(tx, "notes", "folder_id")? {
        tx.execute_batch(
            "ALTER TABLE notes ADD COLUMN folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL;",
        )?;
    }
    if !column_exists(tx, "notes", "parent_note_id")? {
        tx.execute_batch(
            "ALTER TABLE notes ADD COLUMN parent_note_id TEXT REFERENCES notes(id) ON DELETE SET NULL;",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS notes_hierarchy ON notes(folder_id, parent_note_id) WHERE deleted = 0;",
    )?;
    tx.pragma_update(None, "user_version", 2)?;
    Ok(())
}

fn migrate_v2_to_v3(tx: &Connection) -> Result<(), StoreError> {
    if !column_exists(tx, "notes", "blocks_json")? {
        tx.execute_batch("ALTER TABLE notes ADD COLUMN blocks_json TEXT;")?;
    }
    tx.pragma_update(None, "user_version", 3)?;
    Ok(())
}

pub(crate) fn initialize(connection: &mut Connection) -> Result<(), StoreError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? {
        3 => {
            tx.execute_batch(NOTE_AI_CACHE_SCHEMA)?;
        }
        2 => {
            tx.execute_batch(NOTE_AI_CACHE_SCHEMA)?;
            migrate_v2_to_v3(&tx)?;
        }
        1 => {
            migrate_v1_to_v2(&tx)?;
            migrate_v2_to_v3(&tx)?;
        }
        0 => {
            let legacy: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'notes')",
                [],
                |row| row.get(0),
            )?;
            if legacy {
                tx.execute_batch(
                    "DROP TRIGGER notes_insert;
                     DROP TRIGGER notes_delete;
                     DROP TRIGGER notes_update;
                     DROP TABLE notes_fts;
                     ALTER TABLE pinned_views RENAME TO phase0_views;
                     ALTER TABLE notes RENAME TO phase0_notes;",
                )?;
            }
            tx.execute_batch(include_str!("schema.sql"))?;
            if legacy {
                tx.execute_batch(
                    "WITH legacy AS (SELECT rowid, *, lower(hex(id)) AS h FROM phase0_notes)
                     INSERT INTO notes (id, title, markdown, folder_id, parent_note_id, revision, created_at_ms, modified_at_ms, deleted, fts_id)
                     SELECT substr(h, 1, 8) || '-' || substr(h, 9, 4) || '-' || substr(h, 13, 4) ||
                            '-' || substr(h, 17, 4) || '-' || substr(h, 21),
                            '', markdown, NULL, NULL, revision, modified_at_ms, modified_at_ms, 0, rowid
                     FROM legacy;",
                )?;
                {
                    let mut statement = tx.prepare(
                        "SELECT v.note_id, v.spec, n.modified_at_ms
                         FROM phase0_views v JOIN phase0_notes n ON n.id = v.note_id
                         ORDER BY v.id",
                    )?;
                    let mut rows = statement.query([])?;
                    while let Some(row) = rows.next()? {
                        let id: [u8; 16] = row.get(0)?;
                        let mut view: ViewSpec = serde_json::from_str(&row.get::<_, String>(1)?)?;
                        view.source_note = NoteId::from_u128(u128::from_be_bytes(id));
                        persist_view(&tx, &view, row.get(2)?)?;
                    }
                }
                tx.execute_batch("DROP TABLE phase0_views; DROP TABLE phase0_notes;")?;
            }
            tx.pragma_update(None, "user_version", 3)?;
        }
        version => return Err(StoreError::UnsupportedSchema(version)),
    }
    tx.execute_batch(CONTEXT_SCHEMA)?;
    tx.execute_batch(crate::assets::ASSETS_SCHEMA)?;
    tx.commit()?;
    Ok(())
}
