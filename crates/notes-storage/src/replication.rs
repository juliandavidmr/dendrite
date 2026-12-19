use std::collections::HashMap;

use notes_domain::{Note, NoteId, ViewSpec, ViewSpecId};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::{
    INSERT_NOTE, NOTE_FIELDS, SqliteNoteStore, StoreError, note_id, now_ms, persist_view, read_note,
};

const LOG: &str = "desktop_sync_log";

#[derive(Default)]
pub struct SyncSnapshot {
    pub notes: HashMap<NoteId, Note>,
    pub views: HashMap<ViewSpecId, ViewSpec>,
    pub edges: HashMap<NoteId, Vec<NoteId>>,
}

impl SqliteNoteStore {
    /// Read and write the projection and its operation log in one SQLite transaction.
    pub fn sync_transaction<T, E: From<StoreError>>(
        &mut self,
        merge: impl FnOnce(&SyncSnapshot, Option<&str>) -> Result<(SyncSnapshot, String, T), E>,
    ) -> Result<T, E> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let current = snapshot(&tx)?;
        let log = crate::get_setting(&tx, LOG)?;
        let (next, log, result) = merge(&current, log.as_deref())?;
        apply(&tx, &current, &next)?;
        crate::save_setting(&tx, LOG, &log)?;
        tx.commit().map_err(StoreError::from)?;
        Ok(result)
    }
}

fn snapshot(db: &Connection) -> Result<SyncSnapshot, StoreError> {
    let mut result = SyncSnapshot::default();
    let mut notes = db.prepare(&format!("SELECT {NOTE_FIELDS} FROM notes"))?;
    for note in notes.query_map([], read_note)? {
        let note = note?;
        result.notes.insert(note.id, note);
    }
    let mut views = db.prepare("SELECT spec_json FROM pinned_views")?;
    for row in views.query_map([], |row| row.get::<_, String>(0))? {
        let view: ViewSpec = serde_json::from_str(&row?)?;
        result.views.insert(view.id, view);
    }
    let mut edges =
        db.prepare("SELECT dependent_id, dependency_id FROM note_edges ORDER BY dependency_id")?;
    for edge in edges.query_map([], |row| Ok((note_id(row, 0)?, note_id(row, 1)?)))? {
        let (dependent, dependency) = edge?;
        result.edges.entry(dependent).or_default().push(dependency);
    }
    Ok(result)
}

fn apply(db: &Connection, old: &SyncSnapshot, next: &SyncSnapshot) -> Result<(), StoreError> {
    let existing_folders = crate::load_folder_parents(db)?;
    let changed_notes: Vec<_> = next
        .notes
        .values()
        .filter(|note| old.notes.get(&note.id) != Some(*note))
        .collect();
    for note in &changed_notes {
        let folder_id = note
            .folder_id
            .filter(|fid| existing_folders.contains_key(fid))
            .map(|f| f.0.to_string());
        let blocks_json = crate::serialize_blocks(note.document.as_ref())?;
        db.execute(
            &format!(
                "{INSERT_NOTE}
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, markdown = excluded.markdown,
             blocks_json = excluded.blocks_json,
             folder_id = excluded.folder_id,
             revision = notes.revision + 1, modified_at_ms = excluded.modified_at_ms,
             deleted = excluded.deleted"
            ),
            params![
                note.id.0.to_string(),
                note.title,
                note.markdown,
                blocks_json,
                folder_id,
                Option::<String>::None,
                note.sync.revision,
                note.sync.created_at_ms,
                note.sync.modified_at_ms,
                note.sync.deleted
            ],
        )?;
    }
    let existing_notes = crate::load_live_note_parents(db)?;
    for note in &changed_notes {
        if note.sync.deleted {
            db.execute(
                "UPDATE notes SET parent_note_id = NULL WHERE id = ?1",
                [note.id.0.to_string()],
            )?;
            continue;
        }
        let parent_id = note
            .parent_note_id
            .filter(|pid| *pid != note.id && existing_notes.contains_key(pid))
            .map(|p| p.0.to_string());
        db.execute(
            "UPDATE notes SET parent_note_id = ?2 WHERE id = ?1",
            params![note.id.0.to_string(), parent_id],
        )?;
    }
    for id in old.views.keys().filter(|id| !next.views.contains_key(id)) {
        db.execute("DELETE FROM pinned_views WHERE id = ?1", [id.0.to_string()])?;
    }
    for view in next
        .views
        .values()
        .filter(|view| old.views.get(&view.id) != Some(*view))
    {
        persist_view(db, view, now_ms())?;
    }
    for id in old
        .edges
        .keys()
        .chain(next.edges.keys().filter(|id| !old.edges.contains_key(id)))
    {
        if old.edges.get(id) != next.edges.get(id) {
            crate::replace_edges(db, *id, next.edges.get(id).map_or(&[], Vec::as_slice))?;
        }
    }
    Ok(())
}
