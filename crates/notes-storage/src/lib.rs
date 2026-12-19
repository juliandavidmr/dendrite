mod assets;
mod context;
mod migrate;
mod portability;
mod replication;
mod search;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    error::Error,
    fmt, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use notes_domain::{
    BlockDocument, DependencyEdge, Folder, FolderId, MAX_FOLDER_DEPTH, MAX_NOTE_HIERARCHY_DEPTH,
    Note, NoteId, ProactiveAnalysis, SyncMeta, ViewSpec, ViewSpecId,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

pub use assets::{Asset, AssetMeta, MAX_ASSET_BYTES, asset_hash, sniff_image};
pub use context::StoredFacts;
pub use replication::SyncSnapshot;
pub use search::{NoteCandidate, NoteSearchHit};

#[derive(Debug)]
pub enum StoreError {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    Io(io::Error),
    StaleRevision,
    NoteNotFound(NoteId),
    FolderNotFound(FolderId),
    MaxDepthExceeded { max: usize },
    CycleDetected,
    InvalidFolderName,
    UnsupportedSchema(i64),
    UnsupportedImage,
    AssetTooLarge { max: usize },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sql(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::StaleRevision => {
                f.write_str("The note was updated elsewhere. Reopen it before saving.")
            }
            Self::NoteNotFound(id) => write!(f, "Note {} was not found.", id.0),
            Self::FolderNotFound(id) => write!(f, "Folder {} was not found.", id.0),
            Self::MaxDepthExceeded { max } => {
                write!(f, "Maximum nesting depth of {max} levels exceeded.")
            }
            Self::CycleDetected => {
                f.write_str("Cannot move an item inside itself or one of its descendants.")
            }
            Self::InvalidFolderName => f.write_str("Folder name cannot be empty."),
            Self::UnsupportedSchema(version) => write!(f, "Unsupported storage schema: {version}."),
            Self::UnsupportedImage => {
                f.write_str("Unsupported image. Use PNG, JPEG, WebP, GIF, BMP, TIFF or SVG.")
            }
            Self::AssetTooLarge { max } => {
                write!(f, "The image is larger than {} MiB.", max / (1024 * 1024))
            }
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Sql(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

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

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub trait NoteStore {
    fn create_note(&mut self, title: &str, markdown: &str) -> Result<Note, StoreError>;
    fn create_note_in(
        &mut self,
        title: &str,
        markdown: &str,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<Note, StoreError>;
    fn move_note(
        &mut self,
        id: NoteId,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<Note, StoreError>;
    fn create_folder(
        &mut self,
        name: &str,
        parent_id: Option<FolderId>,
    ) -> Result<Folder, StoreError>;
    fn rename_folder(&mut self, id: FolderId, name: &str) -> Result<Folder, StoreError>;
    fn move_folder(
        &mut self,
        id: FolderId,
        new_parent: Option<FolderId>,
    ) -> Result<Folder, StoreError>;
    fn delete_folder(&mut self, id: FolderId) -> Result<(), StoreError>;
    fn list_folders(&self) -> Result<Vec<Folder>, StoreError>;
    /// Includes tombstones so callers can read sync metadata.
    fn get_note(&self, id: NoteId) -> Result<Option<Note>, StoreError>;
    /// Updates a live note only if the input revision matches; returns the freshly stored note.
    fn upsert_note(&mut self, note: &Note) -> Result<Note, StoreError>;
    /// Moves a note to the trash. Its folder and parent are kept so it can be restored in place;
    /// live children are promoted to the deleted note's parent.
    fn soft_delete_note(&mut self, id: NoteId) -> Result<(), StoreError>;
    /// Trashed notes that can still be restored, most recently deleted first.
    fn list_trashed_notes(&self) -> Result<Vec<Note>, StoreError>;
    /// Restores a trashed note to its original folder/parent when they still exist,
    /// otherwise to the root.
    fn restore_note(&mut self, id: NoteId) -> Result<Note, StoreError>;
    /// Permanently erases a trashed note's content. The tombstone row stays for sync.
    fn purge_note(&mut self, id: NoteId) -> Result<(), StoreError>;
    fn list_notes(&self) -> Result<Vec<Note>, StoreError>;
    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<NoteSearchHit>, StoreError>;
    fn find_note_candidates(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<NoteCandidate>, StoreError>;
    fn save_pinned_view(&mut self, view: &ViewSpec) -> Result<(), StoreError>;
    fn list_pinned_views(&self, id: NoteId) -> Result<Vec<ViewSpec>, StoreError>;
    fn delete_pinned_view(&mut self, id: ViewSpecId) -> Result<(), StoreError>;
    fn replace_note_edges(
        &mut self,
        dependent: NoteId,
        dependencies: &[NoteId],
    ) -> Result<(), StoreError>;
    fn load_all_edges(&self) -> Result<Vec<DependencyEdge>, StoreError>;
    fn save_setting(&mut self, key: &str, value_json: &str) -> Result<(), StoreError>;
    fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError>;
    fn save_ai_cache(
        &mut self,
        note_id: NoteId,
        source_markdown: &str,
        analysis: &ProactiveAnalysis,
    ) -> Result<(), StoreError>;
    fn load_ai_cache(
        &self,
        note_id: NoteId,
        expected_markdown: &str,
    ) -> Result<Option<ProactiveAnalysis>, StoreError>;
    fn clear_ai_cache(&mut self, note_id: NoteId) -> Result<(), StoreError>;
    fn export_note_markdown(
        &self,
        id: NoteId,
        path: &Path,
        overwrite: bool,
    ) -> Result<(), StoreError> {
        let note = self
            .get_note(id)?
            .filter(|note| !note.sync.deleted)
            .ok_or(StoreError::NoteNotFound(id))?;
        portability::write_markdown(path, &note.markdown, overwrite)
    }
    fn export_all_markdown(&self, dir: &Path) -> Result<Vec<std::path::PathBuf>, StoreError> {
        portability::export_all(dir, self.list_notes()?)
    }
    fn import_markdown_file(&mut self, path: &Path) -> Result<Note, StoreError> {
        let markdown = std::fs::read_to_string(path)?;
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Untitled");
        self.create_note(title, &markdown)
    }
    fn backup_database(&self, dest_path: &Path) -> Result<(), StoreError>;

    // Phase 0 editor compatibility.
    fn get(&self, id: NoteId) -> Result<Option<Note>, StoreError> {
        Ok(self.get_note(id)?.filter(|note| !note.sync.deleted))
    }
    fn save(&mut self, note: &Note) -> Result<(), StoreError>;
    fn search(&self, query: &str) -> Result<Vec<NoteId>, StoreError> {
        Ok(self
            .search_notes(query, usize::MAX)?
            .into_iter()
            .map(|hit| hit.id)
            .collect())
    }
    fn markdown(&self, id: NoteId) -> Result<Option<String>, StoreError> {
        Ok(self.get(id)?.map(|note| note.markdown))
    }
    fn pinned_views(&self, id: NoteId) -> Result<Vec<ViewSpec>, StoreError> {
        self.list_pinned_views(id)
    }
}

pub struct SqliteNoteStore(Connection);

impl SqliteNoteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let mut connection = Connection::open(path)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        migrate::initialize(&mut connection)?;
        Ok(Self(connection))
    }

    pub fn first_note_id(&self) -> Result<Option<NoteId>, StoreError> {
        Ok(self
            .0
            .query_row(
                "SELECT id FROM notes WHERE deleted = 0 ORDER BY fts_id LIMIT 1",
                [],
                |row| note_id(row, 0),
            )
            .optional()?)
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn new_u128(connection: &Connection) -> rusqlite::Result<u128> {
    let bytes: [u8; 16] = connection.query_row("SELECT randomblob(16)", [], |row| row.get(0))?;
    const VERSION_VARIANT: u128 = 0x00000000_0000_f000_c000_000000000000;
    Ok((u128::from_be_bytes(bytes) & !VERSION_VARIANT) | 0x00000000_0000_4000_8000_000000000000)
}

fn new_id(connection: &Connection) -> rusqlite::Result<NoteId> {
    Ok(NoteId::from_u128(new_u128(connection)?))
}

fn new_folder_id(connection: &Connection) -> rusqlite::Result<FolderId> {
    Ok(FolderId::from_u128(new_u128(connection)?))
}

fn note_id(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<NoteId> {
    row.get::<_, String>(index)?
        .parse()
        .map(NoteId)
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
}

fn opt_note_id(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<NoteId>> {
    match row.get::<_, Option<String>>(index)? {
        Some(raw) => raw.parse().map(NoteId).map(Some).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        }),
        None => Ok(None),
    }
}

fn folder_id(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<FolderId> {
    row.get::<_, String>(index)?
        .parse()
        .map(FolderId)
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
}

fn opt_folder_id(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<FolderId>> {
    match row.get::<_, Option<String>>(index)? {
        Some(raw) => raw.parse().map(FolderId).map(Some).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        }),
        None => Ok(None),
    }
}

fn read_folder(row: &rusqlite::Row<'_>) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: folder_id(row, 0)?,
        name: row.get(1)?,
        parent_id: opt_folder_id(row, 2)?,
        sort_order: row.get(3)?,
        created_at_ms: row.get(4)?,
        modified_at_ms: row.get(5)?,
    })
}

pub(crate) fn serialize_blocks(doc: Option<&BlockDocument>) -> Result<Option<String>, StoreError> {
    doc.map(|d| serde_json::to_string(&d.without_ephemeral_views()))
        .transpose()
        .map_err(StoreError::from)
}

fn read_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    let blocks_json: Option<String> = row.get(3)?;
    let document = blocks_json
        .as_deref()
        .map(|raw| {
            serde_json::from_str::<BlockDocument>(raw).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()?;
    Ok(Note {
        id: note_id(row, 0)?,
        title: row.get(1)?,
        markdown: row.get(2)?,
        document,
        folder_id: opt_folder_id(row, 4)?,
        parent_note_id: opt_note_id(row, 5)?,
        sync: SyncMeta {
            revision: row.get(6)?,
            created_at_ms: row.get(7)?,
            modified_at_ms: row.get(8)?,
            deleted: row.get(9)?,
        },
    })
}

const FOLDER_FIELDS: &str = "id, name, parent_id, sort_order, created_at_ms, modified_at_ms";
const NOTE_FIELDS: &str = "id, title, markdown, blocks_json, folder_id, parent_note_id, revision, created_at_ms, modified_at_ms, deleted";
const INSERT_NOTE: &str =
    "INSERT INTO notes (id,title,markdown,blocks_json,folder_id,parent_note_id,revision,created_at_ms,modified_at_ms,deleted,fts_id)
     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,(SELECT coalesce(max(fts_id),0)+1 FROM notes))";

fn normalize_folder_name(name: &str) -> Result<&str, StoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(StoreError::InvalidFolderName);
    }
    Ok(trimmed)
}

fn ancestor_depth_and_cycle<K: Copy + Eq + std::hash::Hash>(
    parents: &HashMap<K, Option<K>>,
    target_parent: K,
    moving: Option<K>,
) -> Result<usize, StoreError> {
    let mut depth = 0usize;
    let mut current = Some(target_parent);
    let mut seen = HashSet::new();
    while let Some(node) = current {
        if moving == Some(node) || !seen.insert(node) {
            return Err(StoreError::CycleDetected);
        }
        depth += 1;
        current = parents.get(&node).copied().flatten();
    }
    Ok(depth)
}

fn subtree_height<K: Copy + Eq + std::hash::Hash>(
    parents: &HashMap<K, Option<K>>,
    root: K,
) -> usize {
    let mut children: HashMap<K, Vec<K>> = HashMap::new();
    for (&node, &parent) in parents {
        if let Some(p) = parent {
            children.entry(p).or_default().push(node);
        }
    }
    let mut max_height = 1usize;
    let mut stack = vec![(root, 1usize)];
    let mut visited = HashSet::new();
    visited.insert(root);
    while let Some((node, height)) = stack.pop() {
        if height > max_height {
            max_height = height;
        }
        if let Some(kids) = children.get(&node) {
            for &kid in kids {
                if visited.insert(kid) {
                    stack.push((kid, height + 1));
                }
            }
        }
    }
    max_height
}

fn load_folder_parents(db: &Connection) -> Result<HashMap<FolderId, Option<FolderId>>, StoreError> {
    let mut stmt = db.prepare("SELECT id, parent_id FROM folders")?;
    let rows = stmt.query_map([], |row| Ok((folder_id(row, 0)?, opt_folder_id(row, 1)?)))?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, parent) = row?;
        map.insert(id, parent);
    }
    Ok(map)
}

fn load_live_note_parents(db: &Connection) -> Result<HashMap<NoteId, Option<NoteId>>, StoreError> {
    let mut stmt = db.prepare("SELECT id, parent_note_id FROM notes WHERE deleted = 0")?;
    let rows = stmt.query_map([], |row| Ok((note_id(row, 0)?, opt_note_id(row, 1)?)))?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, parent) = row?;
        map.insert(id, parent);
    }
    Ok(map)
}

fn ensure_folder_exists(db: &Connection, id: FolderId) -> Result<(), StoreError> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM folders WHERE id = ?1)",
        [id.0.to_string()],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::FolderNotFound(id));
    }
    Ok(())
}

fn live_note_folder(db: &Connection, id: NoteId) -> Result<Option<FolderId>, StoreError> {
    db.query_row(
        "SELECT folder_id FROM notes WHERE id = ?1 AND deleted = 0",
        [id.0.to_string()],
        |row| opt_folder_id(row, 0),
    )
    .optional()?
    .ok_or(StoreError::NoteNotFound(id))
}

fn persist_view(connection: &Connection, view: &ViewSpec, now: i64) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO pinned_views (id,source_note_id,label,spec_json,created_at_ms,modified_at_ms)
         VALUES (?1,?2,?3,?4,?5,?5)
         ON CONFLICT(id) DO UPDATE SET source_note_id = excluded.source_note_id,
             label = excluded.label, spec_json = excluded.spec_json,
             modified_at_ms = max(pinned_views.modified_at_ms + 1, excluded.modified_at_ms)",
        params![
            view.id.0.to_string(),
            view.source_note.0.to_string(),
            view.label,
            serde_json::to_string(view)?,
            now
        ],
    )?;
    Ok(())
}

impl NoteStore for SqliteNoteStore {
    fn create_note(&mut self, title: &str, markdown: &str) -> Result<Note, StoreError> {
        self.create_note_in(title, markdown, None, None)
    }

    fn create_note_in(
        &mut self,
        title: &str,
        markdown: &str,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<Note, StoreError> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let effective_folder = if let Some(pid) = parent_note_id {
            let parent_folder = live_note_folder(&tx, pid)?;
            let parents = load_live_note_parents(&tx)?;
            let parent_depth = ancestor_depth_and_cycle(&parents, pid, None)?;
            if parent_depth + 1 > MAX_NOTE_HIERARCHY_DEPTH {
                return Err(StoreError::MaxDepthExceeded {
                    max: MAX_NOTE_HIERARCHY_DEPTH,
                });
            }
            parent_folder
        } else {
            if let Some(fid) = folder_id {
                ensure_folder_exists(&tx, fid)?;
            }
            folder_id
        };
        let id = new_id(&tx)?;
        let now = now_ms();
        let initial_doc = BlockDocument::from_markdown(markdown);
        let blocks_json = serialize_blocks(Some(&initial_doc))?;
        let note = tx.query_row(
            &format!("{INSERT_NOTE} RETURNING {NOTE_FIELDS}"),
            params![
                id.0.to_string(),
                title,
                markdown,
                blocks_json,
                effective_folder.map(|f| f.0.to_string()),
                parent_note_id.map(|p| p.0.to_string()),
                1,
                now,
                now,
                false
            ],
            read_note,
        )?;
        tx.commit()?;
        Ok(note)
    }

    fn move_note(
        &mut self,
        id: NoteId,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<Note, StoreError> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = live_note_folder(&tx, id)?;
        let parents = load_live_note_parents(&tx)?;
        let effective_folder = if let Some(pid) = parent_note_id {
            if pid == id {
                return Err(StoreError::CycleDetected);
            }
            let parent_folder = live_note_folder(&tx, pid)?;
            let parent_depth = ancestor_depth_and_cycle(&parents, pid, Some(id))?;
            let height = subtree_height(&parents, id);
            if parent_depth + height > MAX_NOTE_HIERARCHY_DEPTH {
                return Err(StoreError::MaxDepthExceeded {
                    max: MAX_NOTE_HIERARCHY_DEPTH,
                });
            }
            parent_folder
        } else {
            if let Some(fid) = folder_id {
                ensure_folder_exists(&tx, fid)?;
            }
            folder_id
        };
        let now = now_ms();
        let folder_param = effective_folder.map(|f| f.0.to_string());
        let parent_param = parent_note_id.map(|p| p.0.to_string());
        let updated = tx.query_row(
            &format!(
                "UPDATE notes SET folder_id = ?2, parent_note_id = ?3,
                     revision = revision + 1, modified_at_ms = max(modified_at_ms + 1, ?4)
                 WHERE id = ?1 AND deleted = 0
                 RETURNING {NOTE_FIELDS}"
            ),
            params![id.0.to_string(), folder_param, parent_param, now],
            read_note,
        )?;
        let mut children: HashMap<NoteId, Vec<NoteId>> = HashMap::new();
        for (&note_id, &parent) in &parents {
            if let Some(p) = parent {
                children.entry(p).or_default().push(note_id);
            }
        }
        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();
        visited.insert(id);
        if let Some(kids) = children.get(&id) {
            for &kid in kids {
                if visited.insert(kid) {
                    queue.push_back(kid);
                }
            }
        }
        if !queue.is_empty() {
            let mut update_desc =
                tx.prepare("UPDATE notes SET folder_id = ?2 WHERE id = ?1 AND deleted = 0")?;
            while let Some(desc_id) = queue.pop_front() {
                update_desc.execute(params![desc_id.0.to_string(), folder_param])?;
                if let Some(kids) = children.get(&desc_id) {
                    for &kid in kids {
                        if visited.insert(kid) {
                            queue.push_back(kid);
                        }
                    }
                }
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    fn create_folder(
        &mut self,
        name: &str,
        parent_id: Option<FolderId>,
    ) -> Result<Folder, StoreError> {
        let name = normalize_folder_name(name)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(pid) = parent_id {
            ensure_folder_exists(&tx, pid)?;
            let parents = load_folder_parents(&tx)?;
            let parent_depth = ancestor_depth_and_cycle(&parents, pid, None)?;
            if parent_depth + 1 > MAX_FOLDER_DEPTH {
                return Err(StoreError::MaxDepthExceeded {
                    max: MAX_FOLDER_DEPTH,
                });
            }
        }
        let id = new_folder_id(&tx)?;
        let now = now_ms();
        let folder = tx.query_row(
            &format!(
                "INSERT INTO folders (id, name, parent_id, sort_order, created_at_ms, modified_at_ms)
                 VALUES (?1, ?2, ?3, 0, ?4, ?4)
                 RETURNING {FOLDER_FIELDS}"
            ),
            params![id.0.to_string(), name, parent_id.map(|p| p.0.to_string()), now],
            read_folder,
        )?;
        tx.commit()?;
        Ok(folder)
    }

    fn rename_folder(&mut self, id: FolderId, name: &str) -> Result<Folder, StoreError> {
        let name = normalize_folder_name(name)?;
        let now = now_ms();
        self.0
            .query_row(
                &format!(
                    "UPDATE folders SET name = ?2, modified_at_ms = max(modified_at_ms + 1, ?3)
                     WHERE id = ?1
                     RETURNING {FOLDER_FIELDS}"
                ),
                params![id.0.to_string(), name, now],
                read_folder,
            )
            .optional()?
            .ok_or(StoreError::FolderNotFound(id))
    }

    fn move_folder(
        &mut self,
        id: FolderId,
        new_parent: Option<FolderId>,
    ) -> Result<Folder, StoreError> {
        if new_parent == Some(id) {
            return Err(StoreError::CycleDetected);
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_folder_exists(&tx, id)?;
        let parents = load_folder_parents(&tx)?;
        if let Some(pid) = new_parent {
            ensure_folder_exists(&tx, pid)?;
            let target_depth = ancestor_depth_and_cycle(&parents, pid, Some(id))?;
            let height = subtree_height(&parents, id);
            if target_depth + height > MAX_FOLDER_DEPTH {
                return Err(StoreError::MaxDepthExceeded {
                    max: MAX_FOLDER_DEPTH,
                });
            }
        }
        let now = now_ms();
        let updated = tx.query_row(
            &format!(
                "UPDATE folders SET parent_id = ?2, modified_at_ms = max(modified_at_ms + 1, ?3)
                 WHERE id = ?1
                 RETURNING {FOLDER_FIELDS}"
            ),
            params![id.0.to_string(), new_parent.map(|p| p.0.to_string()), now],
            read_folder,
        )?;
        tx.commit()?;
        Ok(updated)
    }

    fn delete_folder(&mut self, id: FolderId) -> Result<(), StoreError> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let parent_id: Option<FolderId> = tx
            .query_row(
                "SELECT parent_id FROM folders WHERE id = ?1",
                [id.0.to_string()],
                |row| opt_folder_id(row, 0),
            )
            .optional()?
            .ok_or(StoreError::FolderNotFound(id))?;
        let parent_param = parent_id.map(|p| p.0.to_string());
        let id_param = id.0.to_string();
        tx.execute(
            "UPDATE folders SET parent_id = ?1 WHERE parent_id = ?2",
            params![parent_param, id_param],
        )?;
        tx.execute(
            "UPDATE notes SET folder_id = ?1 WHERE folder_id = ?2",
            params![parent_param, id_param],
        )?;
        tx.execute("DELETE FROM folders WHERE id = ?1", [&id_param])?;
        tx.commit()?;
        Ok(())
    }

    fn list_folders(&self) -> Result<Vec<Folder>, StoreError> {
        let mut statement = self.0.prepare(&format!(
            "SELECT {FOLDER_FIELDS} FROM folders
             ORDER BY sort_order ASC, lower(name) ASC, created_at_ms ASC, id ASC"
        ))?;
        Ok(statement
            .query_map([], read_folder)?
            .collect::<Result<_, _>>()?)
    }

    fn get_note(&self, id: NoteId) -> Result<Option<Note>, StoreError> {
        Ok(self
            .0
            .query_row(
                &format!("SELECT {NOTE_FIELDS} FROM notes WHERE id = ?1"),
                [id.0.to_string()],
                read_note,
            )
            .optional()?)
    }

    fn upsert_note(&mut self, note: &Note) -> Result<Note, StoreError> {
        let now = now_ms();
        let blocks_json = serialize_blocks(note.document.as_ref())?;
        self.0
            .query_row(
                &format!(
                    "{INSERT_NOTE}
              ON CONFLICT(id) DO UPDATE SET title = excluded.title, markdown = excluded.markdown,
                  blocks_json = excluded.blocks_json,
                  revision = notes.revision + 1, modified_at_ms = max(notes.modified_at_ms + 1, ?9)
              WHERE notes.revision = ?11 AND notes.deleted = 0
              RETURNING {NOTE_FIELDS}"
                ),
                params![
                    note.id.0.to_string(),
                    note.title,
                    note.markdown,
                    blocks_json,
                    note.folder_id.map(|f| f.0.to_string()),
                    note.parent_note_id.map(|p| p.0.to_string()),
                    1,
                    now,
                    now,
                    false,
                    note.sync.revision
                ],
                read_note,
            )
            .optional()?
            .ok_or(StoreError::StaleRevision)
    }

    fn soft_delete_note(&mut self, id: NoteId) -> Result<(), StoreError> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let parent_id: Option<Option<NoteId>> = tx
            .query_row(
                "SELECT parent_note_id FROM notes WHERE id = ?1 AND deleted = 0",
                [id.0.to_string()],
                |row| opt_note_id(row, 0),
            )
            .optional()?;
        if let Some(parent) = parent_id {
            let id_param = id.0.to_string();
            tx.execute(
                "UPDATE notes SET parent_note_id = ?1 WHERE parent_note_id = ?2 AND deleted = 0",
                params![parent.map(|p| p.0.to_string()), id_param],
            )?;
            tx.execute(
                "UPDATE notes SET deleted = 1,
                     revision = revision + 1, modified_at_ms = max(modified_at_ms + 1, ?2)
                 WHERE id = ?1 AND deleted = 0",
                params![id_param, now_ms()],
            )?;
            tx.execute("DELETE FROM note_ai_cache WHERE note_id = ?1", [&id_param])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn list_trashed_notes(&self) -> Result<Vec<Note>, StoreError> {
        let mut statement = self.0.prepare(&format!(
            "SELECT {NOTE_FIELDS} FROM notes
             WHERE deleted = 1 AND NOT (title = '' AND markdown = '')
             ORDER BY modified_at_ms DESC, revision DESC, fts_id DESC"
        ))?;
        Ok(statement
            .query_map([], read_note)?
            .collect::<Result<_, _>>()?)
    }

    fn restore_note(&mut self, id: NoteId) -> Result<Note, StoreError> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_param = id.0.to_string();
        let location: Option<(Option<FolderId>, Option<NoteId>)> = tx
            .query_row(
                "SELECT folder_id, parent_note_id FROM notes
                 WHERE id = ?1 AND deleted = 1 AND NOT (title = '' AND markdown = '')",
                [&id_param],
                |row| Ok((opt_folder_id(row, 0)?, opt_note_id(row, 1)?)),
            )
            .optional()?;
        let (folder, parent) = location.ok_or(StoreError::NoteNotFound(id))?;
        let folder = match folder {
            Some(folder) if ensure_folder_exists(&tx, folder).is_ok() => Some(folder),
            _ => None,
        };
        let parents = load_live_note_parents(&tx)?;
        let parent = parent.filter(|parent| parents.contains_key(parent));
        let folder = match parent {
            Some(parent) => live_note_folder(&tx, parent)?,
            None => folder,
        };
        tx.execute(
            "UPDATE notes SET deleted = 0, folder_id = ?2, parent_note_id = ?3,
                 revision = revision + 1, modified_at_ms = max(modified_at_ms + 1, ?4)
             WHERE id = ?1",
            params![
                id_param,
                folder.map(|f| f.0.to_string()),
                parent.map(|p| p.0.to_string()),
                now_ms()
            ],
        )?;
        tx.commit()?;
        self.get(id)?.ok_or(StoreError::NoteNotFound(id))
    }

    fn purge_note(&mut self, id: NoteId) -> Result<(), StoreError> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_param = id.0.to_string();
        let changed = tx.execute(
            "UPDATE notes SET title = '', markdown = '', blocks_json = NULL,
                 folder_id = NULL, parent_note_id = NULL,
                 revision = revision + 1, modified_at_ms = max(modified_at_ms + 1, ?2)
             WHERE id = ?1 AND deleted = 1",
            params![id_param, now_ms()],
        )?;
        if changed == 0 {
            return Err(StoreError::NoteNotFound(id));
        }
        tx.execute(
            "DELETE FROM pinned_views WHERE source_note_id = ?1",
            [&id_param],
        )?;
        tx.execute(
            "DELETE FROM note_edges WHERE dependent_id = ?1 OR dependency_id = ?1",
            [&id_param],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn list_notes(&self) -> Result<Vec<Note>, StoreError> {
        let mut statement = self.0.prepare(&format!(
            "SELECT {NOTE_FIELDS} FROM notes WHERE deleted = 0
                     ORDER BY modified_at_ms DESC, revision DESC, fts_id DESC"
        ))?;
        Ok(statement
            .query_map([], read_note)?
            .collect::<Result<_, _>>()?)
    }

    fn save(&mut self, note: &Note) -> Result<(), StoreError> {
        let blocks_json = serialize_blocks(note.document.as_ref())?;
        let changed = self.0.execute(
            &format!("{INSERT_NOTE}
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, markdown = excluded.markdown,
                 blocks_json = excluded.blocks_json,
                 folder_id = excluded.folder_id, parent_note_id = excluded.parent_note_id,
                 revision = excluded.revision, modified_at_ms = excluded.modified_at_ms, deleted = excluded.deleted
             WHERE excluded.revision > notes.revision AND notes.deleted = 0"),
            params![
                note.id.0.to_string(),
                note.title,
                note.markdown,
                blocks_json,
                note.folder_id.map(|f| f.0.to_string()),
                note.parent_note_id.map(|p| p.0.to_string()),
                note.sync.revision,
                note.sync.created_at_ms,
                note.sync.modified_at_ms,
                note.sync.deleted
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::StaleRevision);
        }
        Ok(())
    }

    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<NoteSearchHit>, StoreError> {
        search::search(&self.0, query, limit)
    }

    fn find_note_candidates(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<NoteCandidate>, StoreError> {
        search::candidates(&self.0, query, limit)
    }

    fn save_pinned_view(&mut self, view: &ViewSpec) -> Result<(), StoreError> {
        persist_view(&self.0, view, now_ms())
    }

    fn list_pinned_views(&self, id: NoteId) -> Result<Vec<ViewSpec>, StoreError> {
        let mut statement = self.0.prepare(
            "SELECT spec_json FROM pinned_views WHERE source_note_id = ?1 ORDER BY created_at_ms, id",
        )?;
        statement
            .query_map([id.0.to_string()], |row| row.get::<_, String>(0))?
            .map(|result| Ok(serde_json::from_str(&result?)?))
            .collect()
    }

    fn delete_pinned_view(&mut self, id: ViewSpecId) -> Result<(), StoreError> {
        self.0
            .execute("DELETE FROM pinned_views WHERE id = ?1", [id.0.to_string()])?;
        Ok(())
    }

    fn replace_note_edges(
        &mut self,
        dependent: NoteId,
        dependencies: &[NoteId],
    ) -> Result<(), StoreError> {
        let tx = self.0.transaction()?;
        replace_edges(&tx, dependent, dependencies)?;
        tx.commit()?;
        Ok(())
    }

    fn load_all_edges(&self) -> Result<Vec<DependencyEdge>, StoreError> {
        let mut statement = self.0.prepare(
            "SELECT dependent_id, dependency_id FROM note_edges ORDER BY dependent_id, dependency_id",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok(DependencyEdge {
                    dependent: note_id(row, 0)?,
                    dependency: note_id(row, 1)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    fn save_setting(&mut self, key: &str, value_json: &str) -> Result<(), StoreError> {
        save_setting(&self.0, key, value_json)
    }

    fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        get_setting(&self.0, key)
    }

    fn save_ai_cache(
        &mut self,
        note_id: NoteId,
        source_markdown: &str,
        analysis: &ProactiveAnalysis,
    ) -> Result<(), StoreError> {
        let analysis_json = serde_json::to_string(analysis)?;
        self.0.execute(
            "INSERT INTO note_ai_cache (note_id, source_markdown, analysis_json, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(note_id) DO UPDATE SET
                 source_markdown = excluded.source_markdown,
                 analysis_json = excluded.analysis_json,
                 updated_at_ms = excluded.updated_at_ms",
            params![
                note_id.0.to_string(),
                source_markdown,
                analysis_json,
                now_ms()
            ],
        )?;
        Ok(())
    }

    fn load_ai_cache(
        &self,
        note_id: NoteId,
        expected_markdown: &str,
    ) -> Result<Option<ProactiveAnalysis>, StoreError> {
        let row: Option<(String, String)> = self
            .0
            .query_row(
                "SELECT source_markdown, analysis_json FROM note_ai_cache WHERE note_id = ?1",
                [note_id.0.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((source_markdown, analysis_json)) = row else {
            return Ok(None);
        };
        if source_markdown != expected_markdown {
            return Ok(None);
        }
        Ok(serde_json::from_str(&analysis_json).ok())
    }

    fn clear_ai_cache(&mut self, note_id: NoteId) -> Result<(), StoreError> {
        self.0.execute(
            "DELETE FROM note_ai_cache WHERE note_id = ?1",
            [note_id.0.to_string()],
        )?;
        Ok(())
    }

    fn backup_database(&self, dest_path: &Path) -> Result<(), StoreError> {
        portability::backup(&self.0, dest_path)
    }
}

fn replace_edges(
    db: &Connection,
    dependent: NoteId,
    dependencies: &[NoteId],
) -> Result<(), StoreError> {
    let dependent = dependent.0.to_string();
    db.execute(
        "DELETE FROM note_edges WHERE dependent_id = ?1",
        [&dependent],
    )?;
    {
        let mut insert = db.prepare(
            "INSERT INTO note_edges (dependent_id, dependency_id) VALUES (?1, ?2)
                 ON CONFLICT(dependent_id, dependency_id) DO NOTHING",
        )?;
        for dependency in dependencies {
            insert.execute(params![dependent, dependency.0.to_string()])?;
        }
    }
    Ok(())
}

fn save_setting(db: &Connection, key: &str, value_json: &str) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO app_settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
        params![key, value_json],
    )?;
    Ok(())
}

fn get_setting(db: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    Ok(db
        .query_row(
            "SELECT value_json FROM app_settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}
