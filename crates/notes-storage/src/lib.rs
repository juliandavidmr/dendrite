use std::{error::Error, fmt, path::Path};

use notes_domain::{Note, NoteId, SyncMeta, ViewSpec};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug)]
pub enum StoreError {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    StaleRevision,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sql(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::StaleRevision => {
                f.write_str("The note was updated elsewhere. Reopen it before saving.")
            }
        }
    }
}

impl Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub trait NoteStore {
    fn get(&self, id: NoteId) -> Result<Option<Note>, StoreError>;
    fn save(&mut self, note: &Note) -> Result<(), StoreError>;
    fn search(&self, fts_query: &str) -> Result<Vec<NoteId>, StoreError>;
    fn markdown(&self, id: NoteId) -> Result<Option<String>, StoreError> {
        Ok(self.get(id)?.map(|note| note.markdown))
    }
    fn save_pinned_view(&mut self, id: NoteId, view: &ViewSpec) -> Result<(), StoreError>;
    fn pinned_views(&self, id: NoteId) -> Result<Vec<ViewSpec>, StoreError>;
}

pub struct SqliteNoteStore(Connection);

impl SqliteNoteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let mut connection = Connection::open(path)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let schema = connection.transaction()?;
        schema.execute_batch(include_str!("schema.sql"))?;
        schema.commit()?;
        Ok(Self(connection))
    }

    pub fn first_note_id(&self) -> Result<Option<NoteId>, StoreError> {
        Ok(self
            .0
            .query_row("SELECT id FROM notes ORDER BY rowid LIMIT 1", [], note_id)
            .optional()?)
    }
}

fn note_id(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteId> {
    let bytes: [u8; 16] = row.get(0)?;
    Ok(NoteId::from_u128(u128::from_be_bytes(bytes)))
}

impl NoteStore for SqliteNoteStore {
    fn get(&self, id: NoteId) -> Result<Option<Note>, StoreError> {
        Ok(self
            .0
            .query_row(
                "SELECT markdown, revision, modified_at_ms FROM notes WHERE id = ?1",
                [id.0.as_bytes()],
                |row| {
                    Ok(Note {
                        id,
                        // shortcut: Phase 0 rows lack MVP metadata, populate it when the schema is upgraded.
                        title: String::new(),
                        markdown: row.get(0)?,
                        sync: SyncMeta {
                            revision: row.get(1)?,
                            modified_at_ms: row.get(2)?,
                            created_at_ms: 0,
                            deleted: false,
                        },
                    })
                },
            )
            .optional()?)
    }

    fn save(&mut self, note: &Note) -> Result<(), StoreError> {
        let changed = self.0.execute(
            "INSERT INTO notes (id, markdown, revision, modified_at_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET markdown = excluded.markdown,
                 revision = excluded.revision, modified_at_ms = excluded.modified_at_ms
             WHERE excluded.revision > notes.revision",
            params![
                note.id.0.as_bytes(),
                note.markdown,
                note.sync.revision,
                note.sync.modified_at_ms
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::StaleRevision);
        }
        Ok(())
    }

    fn search(&self, fts_query: &str) -> Result<Vec<NoteId>, StoreError> {
        let mut stmt = self.0.prepare(
            "SELECT notes.id FROM notes_fts JOIN notes ON notes_fts.rowid = notes.rowid
             WHERE notes_fts MATCH ?1 ORDER BY rank, notes.rowid",
        )?;
        Ok(stmt
            .query_map([fts_query], note_id)?
            .collect::<Result<_, _>>()?)
    }

    fn save_pinned_view(&mut self, id: NoteId, view: &ViewSpec) -> Result<(), StoreError> {
        let spec = serde_json::to_string(view)?;
        self.0.execute(
            "INSERT INTO pinned_views (note_id, spec) VALUES (?1, ?2)",
            params![id.0.as_bytes(), spec],
        )?;
        Ok(())
    }

    fn pinned_views(&self, id: NoteId) -> Result<Vec<ViewSpec>, StoreError> {
        let mut stmt = self
            .0
            .prepare("SELECT spec FROM pinned_views WHERE note_id = ?1 ORDER BY id")?;
        stmt.query_map([id.0.as_bytes()], |row| row.get::<_, String>(0))?
            .map(|result| Ok(serde_json::from_str(&result?)?))
            .collect()
    }
}
