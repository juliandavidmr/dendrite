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

pub(crate) fn initialize(connection: &mut Connection) -> Result<(), StoreError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? {
        1 => {
            tx.execute_batch(NOTE_AI_CACHE_SCHEMA)?;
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
                     INSERT INTO notes (id, title, markdown, revision, created_at_ms, modified_at_ms, deleted, fts_id)
                     SELECT substr(h, 1, 8) || '-' || substr(h, 9, 4) || '-' || substr(h, 13, 4) ||
                            '-' || substr(h, 17, 4) || '-' || substr(h, 21),
                            '', markdown, revision, modified_at_ms, modified_at_ms, 0, rowid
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
            tx.pragma_update(None, "user_version", 1)?;
        }
        version => return Err(StoreError::UnsupportedSchema(version)),
    }
    tx.commit()?;
    Ok(())
}
