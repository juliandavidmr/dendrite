mod context_store;
mod replication;

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    error::Error,
    ops::Range,
    path::Path,
};

use notes_ai::{AiRouter, CurlTransport, MockProvider, ViewSpecCompiler};
use notes_domain::{
    AiRoutingConfig, BlockDocument, CompiledInlineCalc, ControlValue, Folder, FolderId,
    InlineCalcKind, Note, NoteId, ProactiveAnalysis, ProviderConfig, SourceBinding, Suggestion,
    ViewPrimitive, ViewSpec, ViewSpecId,
};
use notes_eval::{
    EvalContext, EvalValue, EvaluatedView, annotate, detect_drift, detect_suggestion_opportunities,
    eval_expr, evaluate_view, extract_note_key_values, extract_vars, format_like_template,
};
use notes_graph::{CycleDiagnostic, DependencyGraph};
use notes_runner::{
    CodeBlock, CodeRunner, ExecutionOutput, ExecutionTrigger, RunnerPolicy, extract_code_blocks,
};
use notes_storage::{Asset, AssetMeta, NoteCandidate, NoteStore, SqliteNoteStore};

use crate::bindings;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BASH_SETTING: &str = "allow_desktop_bash";
const AI_SETTINGS: &str = "ai_routing";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteHeader {
    pub id: NoteId,
    pub title: String,
    pub folder_id: Option<FolderId>,
    pub parent_note_id: Option<NoteId>,
    pub modified_at_ms: i64,
}

/// One segment of a note's breadcrumb.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Crumb {
    Folder(FolderId),
    Note(NoteId),
}

pub struct Desktop {
    store: SqliteNoteStore,
    pub note: Option<Note>,
    pub view: Option<ViewSpec>,
    pub pinned: Vec<ViewSpec>,
    pub folders: Vec<Folder>,
    /// Every note a note depends on (links and view references), for invalidation.
    pub graph: DependencyGraph,
    /// Cycles among value dependencies only: views that read another note. Plain links
    /// are navigation, so two notes linking each other (A → B → A) is not a cycle.
    pub cycles: Vec<CycleDiagnostic>,
    value_graph: DependencyGraph,
    value_edges: HashMap<NoteId, HashSet<NoteId>>,
    pub settings: AiRoutingConfig,
    pub filters: HashMap<String, String>,
    edges: HashMap<NoteId, HashSet<NoteId>>,
    live_edges: HashMap<NoteId, HashSet<NoteId>>,
    headers: Vec<NoteHeader>,
    previews: HashMap<NoteId, String>,
    path_cache: HashMap<NoteId, String>,
    note_cache: RefCell<HashMap<NoteId, (i64, String)>>,
    hierarchy_version: u64,
    dirty: bool,
}

pub fn compiler(config: AiRoutingConfig) -> ViewSpecCompiler<AiRouter> {
    ViewSpecCompiler::new(AiRouter::new(config, CurlTransport))
}

/// A compiler whose desktop CLI runs are killed once `cancel` is set.
pub fn cancellable_compiler(
    config: AiRoutingConfig,
    cancel: notes_ai::CancelToken,
) -> ViewSpecCompiler<AiRouter> {
    ViewSpecCompiler::new(AiRouter::new(config, CurlTransport).with_cancel(cancel))
}

impl Desktop {
    pub fn new(store: SqliteNoteStore) -> Result<Self> {
        let settings = store
            .get_setting(AI_SETTINGS)?
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default();
        let folders = store.list_folders()?;
        let stored_notes = store.list_notes()?;
        let mut previews = HashMap::with_capacity(stored_notes.len());
        let headers = stored_notes
            .into_iter()
            .map(|note| {
                previews.insert(note.id, preview_from_markdown(&note.markdown));
                NoteHeader {
                    id: note.id,
                    title: note.title,
                    folder_id: note.folder_id,
                    parent_note_id: note.parent_note_id,
                    modified_at_ms: note.sync.modified_at_ms,
                }
            })
            .collect();
        let mut app = Self {
            store,
            settings,
            note: None,
            view: None,
            pinned: vec![],
            folders,
            graph: DependencyGraph::default(),
            cycles: vec![],
            value_graph: DependencyGraph::default(),
            value_edges: HashMap::new(),
            filters: HashMap::new(),
            edges: HashMap::new(),
            live_edges: HashMap::new(),
            headers,
            previews,
            path_cache: HashMap::new(),
            note_cache: RefCell::new(HashMap::new()),
            hierarchy_version: 0,
            dirty: false,
        };
        app.rebuild_path_cache();
        app.load_edges()?;
        if let Some((id, _)) = app.notes("")?.first() {
            app.open(*id)?;
        }
        Ok(app)
    }

    pub fn ui_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.store.get_setting(key)?)
    }

    pub fn save_ui_setting(&mut self, key: &str, value_json: &str) -> Result<()> {
        self.store.save_setting(key, value_json)?;
        Ok(())
    }

    /// On unless the user turned it off: blocks still only run on an explicit Run click.
    pub fn allow_bash(&self) -> Result<bool> {
        Ok(self.store.get_setting(BASH_SETTING)?.as_deref() != Some("false"))
    }

    pub fn set_allow_bash(&mut self, enabled: bool) -> Result<()> {
        self.store
            .save_setting(BASH_SETTING, if enabled { "true" } else { "false" })?;
        Ok(())
    }

    pub fn code_blocks(&self) -> Vec<CodeBlock> {
        self.note
            .as_ref()
            .map(|note| extract_code_blocks(&note.markdown))
            .unwrap_or_default()
    }

    pub fn run_block(
        &self,
        block: &CodeBlock,
        trigger: ExecutionTrigger,
    ) -> Result<ExecutionOutput> {
        if !self.code_blocks().contains(block) {
            return Err("This code block changed; review it before running".into());
        }
        let policy = RunnerPolicy {
            allow_bash_desktop: self.allow_bash()?,
            ..RunnerPolicy::default()
        };
        Ok(CodeRunner::execute(block, trigger, &policy)?)
    }

    fn load_edges(&mut self) -> Result<()> {
        self.graph = DependencyGraph::default();
        self.edges.clear();
        for edge in self.store.load_all_edges()? {
            self.edges
                .entry(edge.dependent)
                .or_default()
                .insert(edge.dependency);
        }
        self.live_edges = self
            .edges
            .iter()
            .filter(|(note, _)| self.headers.iter().any(|row| row.id == **note))
            .map(|(&note, dependencies)| {
                (
                    note,
                    dependencies
                        .iter()
                        .filter(|id| self.headers.iter().any(|row| row.id == **id))
                        .copied()
                        .collect(),
                )
            })
            .collect();
        for (&note, dependencies) in &self.live_edges {
            self.graph
                .replace_dependencies(note, dependencies.iter().copied());
        }
        // Value dependencies come from pinned views; only notes with edges can have any.
        self.value_graph = DependencyGraph::default();
        self.value_edges.clear();
        let dependents: Vec<NoteId> = self.live_edges.keys().copied().collect();
        for note in dependents {
            let reads: HashSet<NoteId> = self
                .store
                .list_pinned_views(note)?
                .iter()
                .flat_map(|view| view.referenced_notes.iter().copied())
                .filter(|id| self.headers.iter().any(|row| row.id == *id))
                .collect();
            if !reads.is_empty() {
                self.value_graph
                    .replace_dependencies(note, reads.iter().copied());
                self.value_edges.insert(note, reads);
            }
        }
        self.cycles = self.value_graph.detect_cycles();
        Ok(())
    }

    pub fn notes(&self, query: &str) -> Result<Vec<(NoteId, String)>> {
        let matched = (!query.trim().is_empty())
            .then(|| self.store.search_notes(query, 100))
            .transpose()?
            .map(|hits| hits.into_iter().map(|hit| hit.id).collect::<HashSet<_>>());
        Ok(self
            .headers
            .iter()
            .filter(|row| {
                matched
                    .as_ref()
                    .is_none_or(|matched| matched.contains(&row.id))
            })
            .map(|row| (row.id, row.title.clone()))
            .collect())
    }

    pub fn note_headers(&self) -> &[NoteHeader] {
        &self.headers
    }

    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }

    pub fn folder_depth(&self, id: FolderId) -> usize {
        let map: HashMap<FolderId, Option<FolderId>> =
            self.folders.iter().map(|f| (f.id, f.parent_id)).collect();
        let mut depth = 0usize;
        let mut current = Some(id);
        let mut seen = HashSet::new();
        while let Some(fid) = current {
            if !seen.insert(fid) || !map.contains_key(&fid) {
                break;
            }
            depth += 1;
            current = map.get(&fid).copied().flatten();
        }
        depth
    }

    pub fn folder_path(&self, id: FolderId) -> String {
        let map: HashMap<FolderId, &Folder> = self.folders.iter().map(|f| (f.id, f)).collect();
        let mut parts = Vec::new();
        let mut current = Some(id);
        let mut seen = HashSet::new();
        while let Some(fid) = current {
            if !seen.insert(fid) {
                break;
            }
            let Some(folder) = map.get(&fid) else {
                break;
            };
            parts.push(folder.name.as_str());
            current = folder.parent_id;
        }
        parts.reverse();
        parts.join(" / ")
    }

    pub fn hierarchy_version(&self) -> u64 {
        self.hierarchy_version
    }

    /// Clickable breadcrumb for `id`: folders from the root, then parent notes, then the note.
    pub fn breadcrumbs(&self, id: NoteId) -> Vec<(Crumb, String)> {
        let mut notes = Vec::new();
        let mut seen = HashSet::new();
        let mut current = Some(id);
        let mut folder = None;
        while let Some(note_id) = current {
            if !seen.insert(note_id) {
                break;
            }
            let Some(header) = self.headers.iter().find(|h| h.id == note_id) else {
                break;
            };
            notes.push((Crumb::Note(note_id), header.title.clone()));
            folder = header.folder_id;
            current = header.parent_note_id;
        }
        notes.reverse();
        let mut folders = Vec::new();
        let mut seen_folders = HashSet::new();
        while let Some(folder_id) = folder {
            if !seen_folders.insert(folder_id) {
                break;
            }
            let Some(entry) = self.folders.iter().find(|f| f.id == folder_id) else {
                break;
            };
            folders.push((Crumb::Folder(folder_id), entry.name.clone()));
            folder = entry.parent_id;
        }
        folders.reverse();
        folders.extend(notes);
        folders
    }

    pub fn note_path(&self, id: NoteId) -> String {
        self.path_cache.get(&id).cloned().unwrap_or_default()
    }

    fn rebuild_path_cache(&mut self) {
        let folder_map: HashMap<FolderId, &Folder> =
            self.folders.iter().map(|f| (f.id, f)).collect();
        let note_map: HashMap<NoteId, &NoteHeader> =
            self.headers.iter().map(|h| (h.id, h)).collect();
        let mut folder_paths = HashMap::with_capacity(self.folders.len());
        for folder in &self.folders {
            let mut parts = Vec::new();
            let mut current = Some(folder.id);
            let mut seen = HashSet::new();
            while let Some(fid) = current {
                if !seen.insert(fid) {
                    break;
                }
                let Some(f) = folder_map.get(&fid) else {
                    break;
                };
                parts.push(f.name.as_str());
                current = f.parent_id;
            }
            parts.reverse();
            folder_paths.insert(folder.id, parts.join(" / "));
        }
        self.path_cache.clear();
        self.path_cache.reserve(self.headers.len());
        for header in &self.headers {
            let mut ancestor_titles = Vec::new();
            let mut current = header.parent_note_id;
            let mut seen = HashSet::new();
            seen.insert(header.id);
            while let Some(pid) = current {
                if !seen.insert(pid) {
                    break;
                }
                let Some(parent) = note_map.get(&pid) else {
                    break;
                };
                ancestor_titles.push(parent.title.as_str());
                current = parent.parent_note_id;
            }
            ancestor_titles.reverse();
            let mut parts = Vec::new();
            if let Some(fid) = header.folder_id
                && let Some(fpath) = folder_paths.get(&fid)
                && !fpath.is_empty()
            {
                parts.push(fpath.as_str());
            }
            parts.extend(ancestor_titles);
            self.path_cache.insert(header.id, parts.join(" / "));
        }
        self.hierarchy_version = self.hierarchy_version.wrapping_add(1);
    }

    pub(crate) fn cached_note_markdown(&self, id: NoteId) -> Option<(i64, String)> {
        if let Some(active) = self.note.as_ref().filter(|n| n.id == id) {
            return Some((active.sync.revision, active.markdown.clone()));
        }
        if let Some(entry) = self.note_cache.borrow().get(&id) {
            return Some(entry.clone());
        }
        let note = self.store.get(id).ok().flatten()?;
        let entry = (note.sync.revision, note.markdown);
        self.note_cache.borrow_mut().insert(id, entry.clone());
        Some(entry)
    }

    pub fn referenced_revisions(&self, ids: &[NoteId]) -> Vec<(NoteId, i64)> {
        ids.iter()
            .filter_map(|&id| {
                let rev = self.cached_note_markdown(id)?.0;
                Some((id, rev))
            })
            .collect()
    }

    pub fn note_preview(&self, id: NoteId) -> &str {
        self.previews.get(&id).map_or("", String::as_str)
    }

    fn reload_hierarchy(&mut self) -> Result<()> {
        self.folders = self.store.list_folders()?;
        let stored_notes = self.store.list_notes()?;
        self.previews.clear();
        self.headers = stored_notes
            .into_iter()
            .map(|note| {
                self.previews
                    .insert(note.id, preview_from_markdown(&note.markdown));
                NoteHeader {
                    id: note.id,
                    title: note.title,
                    folder_id: note.folder_id,
                    parent_note_id: note.parent_note_id,
                    modified_at_ms: note.sync.modified_at_ms,
                }
            })
            .collect();
        if let Some(active) = self.note.as_mut()
            && let Some(fresh) = self.headers.iter().find(|h| h.id == active.id)
        {
            active.folder_id = fresh.folder_id;
            active.parent_note_id = fresh.parent_note_id;
        }
        self.note_cache.borrow_mut().clear();
        self.rebuild_path_cache();
        Ok(())
    }

    fn update_header(&mut self, note: &Note) {
        self.headers.retain(|row| row.id != note.id);
        let time = note.sync.modified_at_ms;
        let index = self
            .headers
            .partition_point(|row| row.modified_at_ms > time);
        self.headers.insert(
            index,
            NoteHeader {
                id: note.id,
                title: note.title.clone(),
                folder_id: note.folder_id,
                parent_note_id: note.parent_note_id,
                modified_at_ms: time,
            },
        );
        self.previews
            .insert(note.id, preview_from_markdown(&note.markdown));
        self.note_cache
            .borrow_mut()
            .insert(note.id, (note.sync.revision, note.markdown.clone()));
        self.rebuild_path_cache();
    }

    pub fn open(&mut self, id: NoteId) -> Result<()> {
        // Never drop staged edits when switching notes, even if a caller forgot to flush.
        self.flush_edit()?;
        let note = self.store.get(id)?.ok_or("Note no longer exists")?;
        self.flush_controls()?;
        let pinned = self.store.list_pinned_views(id)?;
        self.leave()?;
        self.note_cache
            .borrow_mut()
            .insert(note.id, (note.sync.revision, note.markdown.clone()));
        self.note = Some(note);
        self.view = pinned.first().cloned();
        self.pinned = pinned;
        self.dirty = false;
        self.graph.mark_clean(id);
        Ok(())
    }

    fn leave(&mut self) -> Result<()> {
        self.dismiss()?;
        self.note = None;
        self.pinned.clear();
        self.dirty = false;
        Ok(())
    }

    #[cfg(test)]
    pub fn create(&mut self) -> Result<()> {
        let _ = self.create_in(None, None)?;
        Ok(())
    }

    pub fn create_in(
        &mut self,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<NoteId> {
        self.create_with_content("Untitled", "", folder_id, parent_note_id)
    }

    pub fn create_recipe_example(&mut self) -> Result<NoteId> {
        use notes_domain::{Expr, ExtractionRule};

        let markdown = "# Pizza dough

Place the cursor on Servings and use the numeric controls. Try What if to preview a change.

Servings: 4
Flour per serving: 125

- [ ] Mix the dough
";
        let id = self.create_with_content("Pizza dough", markdown, None, None)?;
        let ingredient = |field: &str| {
            Box::new(Expr::Field {
                target: Box::new(Expr::Var("recipe".into())),
                field: field.into(),
            })
        };
        self.install(ViewSpec {
            id: ViewSpecId(uuid::Uuid::new_v4()),
            source_note: id,
            label: "Recipe total".into(),
            pinned: true,
            referenced_notes: vec![],
            extraction_rules: vec![ExtractionRule::KeyValueNumbers {
                pattern: String::new(),
                output_var: "recipe".into(),
            }],
            drift_signature: String::new(),
            anchor_line: Some(5),
            anchor_block: None,
            primitive: ViewPrimitive::Metric {
                label: "Total flour".into(),
                value: Expr::Mul(ingredient("Servings"), ingredient("Flour per serving")),
                unit: Some("g".into()),
            },
            controls_state: Default::default(),
        })?;
        Ok(id)
    }

    fn create_with_content(
        &mut self,
        title: &str,
        markdown: &str,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<NoteId> {
        let note = self
            .store
            .create_note_in(title, markdown, folder_id, parent_note_id)?;
        let id = note.id;
        self.update_header(&note);
        self.open(id)?;
        Ok(id)
    }

    pub fn create_folder(&mut self, name: &str, parent_id: Option<FolderId>) -> Result<Folder> {
        let folder = self.store.create_folder(name, parent_id)?;
        self.folders = self.store.list_folders()?;
        self.rebuild_path_cache();
        Ok(folder)
    }

    pub fn rename_folder(&mut self, id: FolderId, name: &str) -> Result<Folder> {
        let folder = self.store.rename_folder(id, name)?;
        self.folders = self.store.list_folders()?;
        self.rebuild_path_cache();
        Ok(folder)
    }

    pub fn move_folder(&mut self, id: FolderId, new_parent: Option<FolderId>) -> Result<Folder> {
        let folder = self.store.move_folder(id, new_parent)?;
        self.folders = self.store.list_folders()?;
        self.rebuild_path_cache();
        Ok(folder)
    }

    pub fn delete_folder(&mut self, id: FolderId) -> Result<()> {
        self.store.delete_folder(id)?;
        self.reload_hierarchy()?;
        Ok(())
    }

    pub fn move_note(
        &mut self,
        id: NoteId,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
    ) -> Result<()> {
        let updated = self.store.move_note(id, folder_id, parent_note_id)?;
        self.reload_hierarchy()?;
        if let Some(active) = self.note.as_mut()
            && active.id == id
        {
            active.sync = updated.sync;
            active.folder_id = updated.folder_id;
            active.parent_note_id = updated.parent_note_id;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn delete(&mut self) -> Result<()> {
        let id = self.note.as_ref().ok_or("No note selected")?.id;
        self.delete_note_by_id(id)
    }

    pub fn delete_note_by_id(&mut self, id: NoteId) -> Result<()> {
        let was_active = self.note.as_ref().is_some_and(|note| note.id == id);
        self.store.soft_delete_note(id)?;
        self.note_cache.borrow_mut().remove(&id);
        self.reload_hierarchy()?;
        if was_active {
            self.note = None;
            self.dirty = false;
            self.filters.clear();
            self.view = None;
            self.pinned.clear();
        }
        self.load_edges()?;
        if was_active && let Some((next_id, _)) = self.notes("")?.first() {
            self.open(*next_id)?;
        }
        Ok(())
    }

    /// Creates a note whose first line is `# title`, so the derived title sticks.
    pub fn create_titled(&mut self, title: &str) -> Result<NoteId> {
        let title = title.trim();
        let title = if title.is_empty() { "Untitled" } else { title };
        self.create_with_content(title, &format!("# {title}"), None, None)
    }

    /// Copies a note next to the original (same folder/parent) as "Title (copy)" and opens it.
    pub fn duplicate_note(&mut self, id: NoteId) -> Result<NoteId> {
        self.flush_edit()?;
        let source = self.store.get(id)?.ok_or("Note no longer exists")?;
        let title = format!("{} (copy)", source.title);
        let markdown = match source.markdown.split_once('\n') {
            Some((first, rest)) if first.trim_start_matches('#').trim() == source.title => {
                format!("# {title}\n{rest}")
            }
            None if source.markdown.trim_start_matches('#').trim() == source.title => {
                format!("# {title}")
            }
            _ => source.markdown.clone(),
        };
        self.create_with_content(&title, &markdown, source.folder_id, source.parent_note_id)
    }

    pub fn trashed_notes(&self) -> Result<Vec<NoteHeader>> {
        Ok(self
            .store
            .list_trashed_notes()?
            .into_iter()
            .map(|note| NoteHeader {
                id: note.id,
                title: note.title,
                folder_id: note.folder_id,
                parent_note_id: note.parent_note_id,
                modified_at_ms: note.sync.modified_at_ms,
            })
            .collect())
    }

    /// Restores a trashed note in place and opens it.
    pub fn restore_note(&mut self, id: NoteId) -> Result<()> {
        let note = self.store.restore_note(id)?;
        self.update_header(&note);
        self.reload_hierarchy()?;
        self.load_edges()?;
        Ok(())
    }

    pub fn purge_note(&mut self, id: NoteId) -> Result<()> {
        self.store.purge_note(id)?;
        self.load_edges()?;
        Ok(())
    }

    pub fn note_exists(&self, id: NoteId) -> bool {
        self.headers.iter().any(|row| row.id == id)
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn stage_edit(&mut self, markdown: String) -> Result<()> {
        let note = self.note.as_mut().ok_or("No note selected")?;
        if note.markdown != markdown {
            note.title = title_from_markdown(&markdown);
            note.markdown = markdown.clone();
            note.document = Some(BlockDocument::from_markdown(&markdown));
            if let Some(header) = self.headers.iter_mut().find(|row| row.id == note.id) {
                header.title = note.title.clone();
            }
            self.previews
                .insert(note.id, preview_from_markdown(&note.markdown));
            self.note_cache
                .borrow_mut()
                .insert(note.id, (note.sync.revision, note.markdown.clone()));
            self.dirty = true;
        }
        Ok(())
    }

    pub fn stage_document(&mut self, document: BlockDocument) -> Result<()> {
        let note = self.note.as_mut().ok_or("No note selected")?;
        let persisted = document.without_ephemeral_views();
        let markdown = persisted.to_markdown();
        if note.document.as_ref() != Some(&persisted) || note.markdown != markdown {
            note.title = title_from_markdown(&markdown);
            note.markdown = markdown;
            note.document = Some(persisted);
            if let Some(header) = self.headers.iter_mut().find(|row| row.id == note.id) {
                header.title = note.title.clone();
            }
            self.previews
                .insert(note.id, preview_from_markdown(&note.markdown));
            self.note_cache
                .borrow_mut()
                .insert(note.id, (note.sync.revision, note.markdown.clone()));
            self.dirty = true;
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn edit_document(&mut self, document: BlockDocument) -> Result<()> {
        self.stage_document(document)?;
        if self.dirty {
            self.flush_edit()?;
        }
        Ok(())
    }

    pub fn flush_edit(&mut self) -> Result<bool> {
        if !self.dirty {
            return Ok(false);
        }
        let note = self.note.clone().ok_or("No note selected")?;
        let saved = self.store.upsert_note(&note)?;
        self.update_header(&saved);
        self.note = Some(saved);
        self.dirty = false;
        self.update_edges()?;
        self.graph.mark_dirty(note.id);
        self.graph.mark_clean(note.id);
        Ok(true)
    }

    pub fn edit(&mut self, markdown: String) -> Result<()> {
        self.stage_edit(markdown)?;
        if self.dirty {
            self.flush_edit()?;
        } else {
            let id = self.note.as_ref().ok_or("No note selected")?.id;
            self.update_edges()?;
            self.graph.mark_dirty(id);
            self.graph.mark_clean(id);
        }
        Ok(())
    }

    fn update_edges(&mut self) -> Result<()> {
        let Some(note) = &self.note else {
            return Ok(());
        };
        let mut persisted = HashSet::new();
        for raw in note
            .markdown
            .match_indices("](dendrite:")
            .filter_map(|(offset, marker)| {
                note.markdown[offset + marker.len()..]
                    .split_once(')')
                    .map(|pair| pair.0)
            })
        {
            if let Ok(uuid) = uuid::Uuid::parse_str(raw) {
                persisted.insert(NoteId(uuid));
            }
        }
        let mut reads: HashSet<NoteId> = self
            .pinned
            .iter()
            .chain(self.view.iter())
            .flat_map(|view| view.referenced_notes.iter().copied())
            .collect();
        persisted.extend(
            self.pinned
                .iter()
                .flat_map(|view| view.referenced_notes.iter().copied()),
        );
        let mut live = persisted.clone();
        live.extend(
            self.view
                .iter()
                .flat_map(|view| view.referenced_notes.iter().copied()),
        );
        let exists = |id: &NoteId| self.headers.iter().any(|row| &row.id == id);
        persisted.retain(exists);
        live.retain(exists);
        reads.retain(exists);
        let previous_reads = self.value_edges.entry(note.id).or_default();
        if *previous_reads != reads {
            self.value_graph
                .replace_dependencies(note.id, reads.iter().copied());
            *previous_reads = reads;
            self.cycles = self.value_graph.detect_cycles();
        }
        let previous = self.edges.entry(note.id).or_default();
        let changed = *previous != persisted;
        if changed {
            self.store
                .replace_note_edges(note.id, &persisted.iter().copied().collect::<Vec<_>>())?;
            *previous = persisted;
        }
        let previous_live = self.live_edges.entry(note.id).or_default();
        if *previous_live != live {
            self.graph
                .replace_dependencies(note.id, live.iter().copied());
            *previous_live = live;
        }
        Ok(())
    }

    pub fn candidates(&self, query: &str) -> Result<Vec<NoteCandidate>> {
        let current = self.note.as_ref().map(|note| note.id);
        Ok(self
            .store
            .find_note_candidates(query, 12)?
            .into_iter()
            .filter(|candidate| Some(candidate.id) != current)
            .collect())
    }

    pub fn linked_note_ids(&self) -> Vec<NoteId> {
        let Some(note) = &self.note else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for raw in note
            .markdown
            .match_indices("](dendrite:")
            .filter_map(|(offset, marker)| {
                note.markdown[offset + marker.len()..]
                    .split_once(')')
                    .map(|pair| pair.0)
            })
        {
            if let Ok(uuid) = uuid::Uuid::parse_str(raw) {
                let id = NoteId(uuid);
                if id != note.id && self.headers.iter().any(|row| row.id == id) && seen.insert(id) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    pub fn candidate_texts(&self, candidates: &[(NoteId, String)]) -> HashMap<NoteId, String> {
        candidates
            .iter()
            .filter_map(|(id, _)| Some((*id, self.cached_note_markdown(*id)?.1)))
            .collect()
    }

    pub fn linked_candidates_with_texts(&self) -> (Vec<(NoteId, String)>, HashMap<NoteId, String>) {
        let mut candidates = Vec::new();
        let mut texts = HashMap::new();
        for id in self.linked_note_ids() {
            if let Some(header) = self.headers.iter().find(|h| h.id == id)
                && let Some((_, md)) = self.cached_note_markdown(id)
            {
                candidates.push((id, header.title.clone()));
                texts.insert(id, md);
            }
        }
        (candidates, texts)
    }

    pub fn intent_candidates(&self, intent: &str) -> Result<Vec<(NoteId, String)>> {
        let mut candidates = Vec::new();
        let mut seen = HashSet::new();
        let note = self.note.as_ref().ok_or("No note selected")?;
        for id in self.linked_note_ids() {
            if let Some(header) = self.headers.iter().find(|h| h.id == id)
                && seen.insert(id)
            {
                candidates.push((id, header.title.clone()));
                if candidates.len() == 24 {
                    return Ok(candidates);
                }
            }
        }
        let prose = format!("{} {intent}", note.markdown).to_lowercase();
        for (id, title) in self.notes("")? {
            if id != note.id
                && title != "Untitled"
                && !seen.contains(&id)
                && prose.contains(&title.to_lowercase())
            {
                seen.insert(id);
                candidates.push((id, title));
                if candidates.len() == 24 {
                    break;
                }
            }
        }
        Ok(candidates)
    }

    pub fn suggestions(&self, selection: Option<Range<usize>>) -> Vec<Suggestion> {
        let Some(note) = &self.note else {
            return vec![];
        };
        let mut result = detect_suggestion_opportunities(note.id, &note.markdown, None);
        if selection.is_some() {
            let selected = detect_suggestion_opportunities(note.id, &note.markdown, selection);
            result.retain(|suggestion| !selected.iter().any(|other| other.id == suggestion.id));
            result.extend(selected);
        }
        result
    }

    pub fn install(&mut self, mut spec: ViewSpec) -> Result<()> {
        let note = self.note.as_ref().ok_or("No note selected")?;
        if spec.source_note != note.id || spec.label.trim().is_empty() {
            return Err("The View Spec must name this note and have a label".into());
        }
        if self.view.as_ref().is_none_or(|view| view.id != spec.id) {
            self.flush_controls()?;
            self.filters.clear();
        }
        spec.pinned |= self.pinned.iter().any(|pinned| pinned.id == spec.id);
        if spec.pinned {
            self.store.save_pinned_view(&spec)?;
            if let Some(current) = self.pinned.iter_mut().find(|view| view.id == spec.id) {
                *current = spec.clone();
            } else {
                self.pinned.push(spec.clone());
            }
        }
        self.view = Some(spec);
        self.update_edges()
    }

    pub fn pin(&mut self, pinned: bool) -> Result<()> {
        let mut spec = self.view.clone().ok_or("No active Derived View")?;
        if !pinned && spec.pinned {
            self.store.delete_pinned_view(spec.id)?;
            self.pinned.retain(|view| view.id != spec.id);
        }
        spec.pinned = pinned;
        self.install(spec)
    }

    pub fn show_pinned(&mut self, id: ViewSpecId) -> Result<()> {
        let index = self
            .pinned
            .iter()
            .position(|spec| spec.id == id)
            .ok_or("Pinned view no longer exists")?;
        self.flush_controls()?;
        self.filters.clear();
        self.view = Some(self.pinned[index].clone());
        self.update_edges()
    }

    pub fn dismiss(&mut self) -> Result<()> {
        self.flush_controls()?;
        self.view = None;
        self.filters.clear();
        self.update_edges()
    }

    pub fn drift(&self) -> bool {
        self.view
            .as_ref()
            .zip(self.note.as_ref())
            .is_some_and(|(view, note)| detect_drift(&view.drift_signature, &note.markdown).drifted)
    }

    fn evaluate(&self, spec: &ViewSpec) -> Result<EvaluatedView> {
        let note = self.note.as_ref().ok_or("No note selected")?;
        self.evaluate_text(spec, &note.markdown, BTreeMap::new(), None)
    }

    pub(crate) fn evaluated_with_bindings(
        &self,
        markdown: &str,
        controls: BTreeMap<String, ControlValue>,
        bindings: Option<&bindings::Inputs>,
    ) -> Result<EvaluatedView> {
        self.evaluate_text(
            self.view.as_ref().ok_or("No active Derived View")?,
            markdown,
            controls,
            bindings,
        )
    }

    #[cfg(test)]
    pub fn evaluated_preview(
        &self,
        markdown: &str,
        controls: BTreeMap<String, ControlValue>,
    ) -> Result<EvaluatedView> {
        self.evaluated_with_bindings(markdown, controls, None)
    }

    fn evaluate_text(
        &self,
        spec: &ViewSpec,
        markdown: &str,
        controls: BTreeMap<String, ControlValue>,
        cached_bindings: Option<&bindings::Inputs>,
    ) -> Result<EvaluatedView> {
        let note = self.note.as_ref().ok_or("No note selected")?;
        let mut ctx = EvalContext {
            controls,
            ..EvalContext::default()
        };
        let mut discovered = None;
        bound_controls(
            &spec.primitive,
            markdown,
            cached_bindings,
            &mut discovered,
            &mut ctx.controls,
        );
        ctx.note_texts.insert(note.id, markdown.to_owned());
        for &id in &spec.referenced_notes {
            if let Some((_, ref_markdown)) = self.cached_note_markdown(id) {
                let mut vars = extract_note_key_values(&ref_markdown);
                vars.extend(extract_vars(&ref_markdown, &spec.extraction_rules));
                ctx.note_vars.insert(id, vars);
                ctx.note_texts.insert(id, ref_markdown);
            }
        }
        if !self.filters.is_empty() {
            let fields = extract_vars(markdown, &spec.extraction_rules);
            for (key, query) in &self.filters {
                if let Some(EvalValue::List(values)) = fields.get(key) {
                    let query = query.to_lowercase();
                    ctx.vars.insert(
                        key.clone(),
                        EvalValue::List(
                            values
                                .iter()
                                .filter(|value| scalar(value).to_lowercase().contains(&query))
                                .cloned()
                                .collect(),
                        ),
                    );
                }
            }
        }
        Ok(evaluate_view(spec, &ctx)?)
    }

    #[cfg(test)]
    pub fn evaluated(&self) -> Result<EvaluatedView> {
        self.evaluate(self.view.as_ref().ok_or("No active Derived View")?)
    }

    pub fn inspect(&mut self, json: &str) -> Result<()> {
        let current = self.view.as_ref().ok_or("No active Derived View")?;
        let mut spec: ViewSpec = serde_json::from_str(json)?;
        if spec.id != current.id || spec.source_note != current.source_note {
            return Err("The view ID and source note cannot change".into());
        }
        for &id in &spec.referenced_notes {
            if id == current.source_note || self.store.get(id)?.is_none() {
                return Err(
                    "Referenced notes must exist and be distinct from the source note".into(),
                );
            }
        }
        spec.pinned = current.pinned;
        // Use the same strict schema and reference validation as compiled views without calling a provider.
        let spec = ViewSpecCompiler::new(MockProvider(json.to_owned()))
            .recompile_on_drift(&spec, self.note.as_ref().ok_or("No note selected")?)?;
        self.evaluate(&spec)?;
        self.install(spec)
    }

    pub fn control(&mut self, id: String, value: ControlValue) -> Result<()> {
        self.stage_control(id, value)?;
        self.flush_controls()
    }

    pub fn stage_control(&mut self, id: String, value: ControlValue) -> Result<()> {
        self.control_view()?.controls_state.insert(id, value);
        Ok(())
    }

    pub fn reset_controls(&mut self) -> Result<()> {
        self.control_view()?.controls_state.clear();
        self.flush_controls()
    }

    fn control_view(&mut self) -> Result<&mut ViewSpec> {
        let view = self.view.as_mut().ok_or("No active Derived View")?;
        let note = self.note.as_ref().ok_or("No note selected")?;
        if view.source_note != note.id || view.label.trim().is_empty() {
            return Err("The View Spec must name this note and have a label".into());
        }
        Ok(view)
    }

    pub fn has_unflushed_controls(&self) -> bool {
        let Some(view) = self.view.as_ref().filter(|view| view.pinned) else {
            return false;
        };
        self.pinned
            .iter()
            .find(|pinned| pinned.id == view.id)
            .is_some_and(|stored| stored.controls_state != view.controls_state)
    }

    pub fn flush_controls(&mut self) -> Result<()> {
        let Some(view) = self.view.as_ref().filter(|view| view.pinned) else {
            return Ok(());
        };
        let stored = self
            .pinned
            .iter_mut()
            .find(|pinned| pinned.id == view.id)
            .ok_or("Pinned view no longer exists")?;
        if stored.controls_state != view.controls_state {
            self.store.save_pinned_view(view)?;
            stored.controls_state.clone_from(&view.controls_state);
        }
        Ok(())
    }

    pub fn apply(&mut self) -> Result<()> {
        let spec = self.view.as_ref().ok_or("No active Derived View")?;
        let body = summary(&self.evaluate(spec)?);
        if body.trim().is_empty() {
            return Err("This view has no results to apply".into());
        }
        let note = self.note.as_ref().ok_or("No note selected")?;
        self.edit(format!(
            "{}\n\n## {}\n\n{}\n",
            note.markdown, spec.label, body
        ))
    }

    pub fn export(&self, id: NoteId, path: &Path) -> Result<()> {
        if path.extension().is_none_or(|ext| ext != "md") {
            return Err("The export path must end in .md".into());
        }
        let markdown = self.portable_markdown(id)?;
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(markdown.as_bytes())?;
        file.sync_all()?;
        self.export_assets(id, path)
    }

    /// Writes the note's images, byte-for-byte, to `assets/` next to the exported file.
    /// Files are named by content hash, so an existing file already holds the same bytes.
    fn export_assets(&self, id: NoteId, path: &Path) -> Result<()> {
        let note = self.store.get(id)?.ok_or("Note no longer exists")?;
        let hashes = note.resolved_document().image_assets();
        if hashes.is_empty() {
            return Ok(());
        }
        let dir = path.parent().unwrap_or(Path::new(".")).join("assets");
        std::fs::create_dir_all(&dir)?;
        for hash in hashes {
            let Some(asset) = self.store.get_asset(&hash)? else {
                continue;
            };
            let target = dir.join(format!("{}.{}", asset.meta.hash, asset.meta.format));
            if !target.exists() {
                std::fs::write(&target, &asset.bytes)?;
            }
        }
        Ok(())
    }

    /// Stores image bytes losslessly in the asset store (deduplicated by content hash).
    pub fn store_image(&mut self, bytes: &[u8]) -> Result<AssetMeta> {
        Ok(self.store.put_asset(bytes)?)
    }

    pub fn image_asset(&self, hash: &str) -> Result<Option<Asset>> {
        Ok(self.store.get_asset(hash)?)
    }

    /// Obsidian-compatible Markdown for a note: note links become `[[Title]]` wikilinks and
    /// blocks are separated so lists, quotes and tables don't swallow the next line.
    pub fn portable_markdown(&self, id: NoteId) -> Result<String> {
        let note = self.store.get(id)?.ok_or("Note no longer exists")?;
        let titles: HashMap<String, String> = self
            .headers
            .iter()
            .map(|header| (header.id.0.to_string(), header.title.clone()))
            .collect();
        Ok(note
            .resolved_document()
            .to_portable_markdown(&|target| titles.get(target).cloned()))
    }

    /// Notes whose saved content links to `id` (Obsidian's backlinks / Notion's "N backlinks").
    pub fn backlinks(&self, id: NoteId) -> Vec<(NoteId, String)> {
        let mut out: Vec<(NoteId, String, i64)> = self
            .edges
            .iter()
            .filter(|(source, targets)| **source != id && targets.contains(&id))
            .filter_map(|(source, _)| {
                self.headers
                    .iter()
                    .find(|header| header.id == *source)
                    .map(|header| (header.id, header.title.clone(), header.modified_at_ms))
            })
            .collect();
        out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        out.into_iter().map(|(id, title, _)| (id, title)).collect()
    }

    /// Note id for a `[[wikilink]]` title (case-insensitive, most recently edited wins).
    pub fn note_by_title(&self, title: &str) -> Option<NoteId> {
        let title = title.trim();
        self.headers
            .iter()
            .find(|header| header.title.eq_ignore_ascii_case(title))
            .map(|header| header.id)
    }

    pub fn save_ai_cache(
        &mut self,
        note_id: NoteId,
        source_markdown: &str,
        analysis: &ProactiveAnalysis,
    ) -> Result<()> {
        self.store
            .save_ai_cache(note_id, source_markdown, analysis)?;
        Ok(())
    }

    pub fn load_ai_cache(
        &self,
        note_id: NoteId,
        expected_markdown: &str,
    ) -> Result<Option<ProactiveAnalysis>> {
        Ok(self.store.load_ai_cache(note_id, expected_markdown)?)
    }

    pub fn save_settings(&mut self, config: AiRoutingConfig) -> Result<()> {
        for provider in config.routes.values().chain(config.default_provider.iter()) {
            if matches!(
                provider,
                ProviderConfig::CloudByok {
                    inline_api_key: Some(_),
                    ..
                }
            ) {
                return Err("Use an environment variable instead of storing a raw API key".into());
            }
        }
        self.store
            .save_setting(AI_SETTINGS, &serde_json::to_string(&config)?)?;
        self.settings = config;
        Ok(())
    }
}

fn bound_controls(
    primitive: &ViewPrimitive,
    markdown: &str,
    cached: Option<&bindings::Inputs>,
    discovered: &mut Option<bindings::Inputs>,
    controls: &mut BTreeMap<String, ControlValue>,
) {
    fn get_inputs<'a>(
        markdown: &str,
        cached: Option<&'a bindings::Inputs>,
        discovered: &'a mut Option<bindings::Inputs>,
    ) -> &'a bindings::Inputs {
        match cached {
            Some(inputs) => inputs,
            None => discovered.get_or_insert_with(|| bindings::discover(markdown)),
        }
    }
    match primitive {
        ViewPrimitive::Stack { children, .. } => {
            for child in children {
                bound_controls(child, markdown, cached, discovered, controls);
            }
        }
        ViewPrimitive::Slider {
            id, label, bind, ..
        } => {
            let model = get_inputs(markdown, cached, discovered);
            if let Some(SourceBinding::TableCell { row_key, column }) = bind {
                if let Some(cell) = bindings::match_table_cell(model, row_key, column)
                    && let Some(number) = cell.number
                {
                    controls.insert(id.clone(), ControlValue::Number(number.value));
                }
            } else if let Some(input) = bindings::match_control(model, bind.as_ref(), id, label) {
                controls.insert(id.clone(), ControlValue::Number(input.value));
            }
        }
        ViewPrimitive::Checkbox { id, bind, .. } => {
            let model = get_inputs(markdown, cached, discovered);
            if let Some(SourceBinding::ChecklistItem { index }) = bind
                && let Some(item) = bindings::match_checklist(model, *index)
            {
                controls.insert(id.clone(), ControlValue::Bool(item.checked));
            }
        }
        ViewPrimitive::Select { id, bind, .. }
        | ViewPrimitive::RadioGroup { id, bind, .. }
        | ViewPrimitive::TextInput { id, bind, .. } => {
            let model = get_inputs(markdown, cached, discovered);
            match bind {
                Some(SourceBinding::TableCell { row_key, column }) => {
                    if let Some(cell) = bindings::match_table_cell(model, row_key, column) {
                        controls.insert(id.clone(), ControlValue::Text(cell.text.clone()));
                    }
                }
                Some(SourceBinding::Key(key)) => {
                    if let Some(input) = model.0.find_input_by_key(key)
                        && let Some(token) = markdown.get(input.range.clone())
                    {
                        controls.insert(id.clone(), ControlValue::Text(token.to_owned()));
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
pub struct AnnotationRow {
    pub line: usize,
    pub anchor_byte: usize,
    pub kind: InlineCalcKind,
    pub expression: String,
    pub display: String,
    pub is_error: bool,
    pub ends_with_equals: bool,
    /// Computed by the AI rather than the local evaluator (checked by the merge tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub is_ai: bool,
    /// A section sum moved from the label introducing the list to its last addend; it reads
    /// "Σ 170" there, since "Monitoreo: 35 = 170" would claim the addend is the total.
    pub is_section_total: bool,
    pub is_loading: bool,
    /// Not a calculation: a slot for the context engine's pills (PR state, release…) on the
    /// block's last line, so they follow its text like calculation pills do.
    pub context_block: Option<notes_domain::BlockId>,
}

fn line_ends_with_prompt(line_text: &str) -> bool {
    line_text.ends_with(':')
        || line_text.ends_with("[ ]")
        || line_text.ends_with("[]")
        || line_text.ends_with('?')
        || line_text.ends_with("___")
}

pub fn annotations(text: &str) -> Vec<AnnotationRow> {
    annotate(text)
        .into_iter()
        .filter_map(|annotation| {
            let end = annotation.source_bytes.end;
            let suffix = text.get(end..)?;
            let line_end = suffix.find('\n').map_or(text.len(), |rel| end + rel);
            let trimmed_end = text.get(..line_end)?.trim_end().len();
            let anchor_byte = trimmed_end.max(end);
            let line_start = text.get(..end)?.rfind('\n').map_or(0, |pos| pos + 1);
            let line_text = text.get(line_start..anchor_byte)?.trim_end();
            let ends_with_equals = text
                .get(end..anchor_byte)
                .is_some_and(|tail| tail.trim_end().ends_with('='))
                || line_ends_with_prompt(line_text);
            Some(AnnotationRow {
                line: annotation.line,
                anchor_byte,
                kind: InlineCalcKind::Equality,
                expression: annotation.expression,
                display: annotation.display,
                is_error: annotation.error.is_some(),
                ends_with_equals,
                is_ai: false,
                is_section_total: false,
                is_loading: false,
                context_block: None,
            })
        })
        .collect()
}

#[derive(Default)]
pub struct InlineCalcSnapshot {
    source: String,
    lines: HashMap<usize, Range<usize>>,
    ambiguous: HashSet<usize>,
}

fn line_spans(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.split_inclusive('\n').scan(0, |start, raw| {
        let span = *start..(*start + raw.trim_end_matches(['\r', '\n']).len());
        *start += raw.len();
        Some(span)
    })
}

fn ambiguous_lines(text: &str) -> HashSet<&str> {
    let mut seen = HashSet::new();
    text.lines()
        .map(str::trim)
        .filter(|line| !seen.insert(*line))
        .collect()
}

pub fn capture_line_snapshots(text: &str, ai_calcs: &[CompiledInlineCalc]) -> InlineCalcSnapshot {
    if ai_calcs.is_empty() {
        return InlineCalcSnapshot::default();
    }
    let spans: Vec<_> = line_spans(text).collect();
    let duplicates = ambiguous_lines(text);
    let lines: HashMap<_, _> = ai_calcs
        .iter()
        .filter_map(|calc| Some((calc.line, spans.get(calc.line)?.clone())))
        .collect();
    let ambiguous = lines
        .iter()
        .filter_map(|(&line, span)| {
            duplicates
                .contains(text[span.clone()].trim())
                .then_some(line)
        })
        .collect();
    InlineCalcSnapshot {
        source: text.to_owned(),
        lines,
        ambiguous,
    }
}

pub fn merged_annotations(
    text: &str,
    ai_calcs: &[CompiledInlineCalc],
    snapshot: &InlineCalcSnapshot,
    ai_pending: bool,
) -> Vec<AnnotationRow> {
    without_literal_values(merge_ai_annotations(
        text,
        annotations(text),
        ai_calcs,
        snapshot,
        ai_pending,
    ))
}

/// Drops pills that only repeat a number already written on the line ("nights = 6" → "= 6").
/// They still cover their line, so the AI cannot fill it with the same value.
fn without_literal_values(mut rows: Vec<AnnotationRow>) -> Vec<AnnotationRow> {
    rows.retain(|row| {
        !(matches!(row.kind, InlineCalcKind::Equality)
            && !row.ends_with_equals
            && !row.is_error
            && is_literal_value(&row.expression))
    });
    rows
}

fn is_literal_value(expression: &str) -> bool {
    let trimmed = expression.trim();
    let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
    unsigned.contains(|c: char| c.is_ascii_digit())
        && unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '$' | '€' | '£' | '%'))
}

pub fn block_annotations(
    note: &Note,
    ai_calcs: &[CompiledInlineCalc],
    snapshot: &InlineCalcSnapshot,
    ai_pending: bool,
) -> Vec<AnnotationRow> {
    let Some(doc) = &note.document else {
        return merged_annotations(&note.markdown, ai_calcs, snapshot, ai_pending);
    };
    let plain = doc.to_eval_markdown_with_map().markdown;
    let lines: Vec<_> = line_spans(&note.markdown).collect();
    let rows = annotations(&plain)
        .into_iter()
        .filter_map(|mut row| {
            let span = lines.get(row.line)?;
            row.anchor_byte = span.start + note.markdown[span.clone()].trim_end().len();
            Some(row)
        })
        .collect();
    without_literal_values(merge_ai_annotations(
        &note.markdown,
        rows,
        ai_calcs,
        snapshot,
        ai_pending,
    ))
}

fn merge_ai_annotations(
    text: &str,
    mut rows: Vec<AnnotationRow>,
    ai_calcs: &[CompiledInlineCalc],
    snapshot: &InlineCalcSnapshot,
    ai_pending: bool,
) -> Vec<AnnotationRow> {
    if ai_calcs.is_empty() {
        return rows;
    }
    let mut covered: HashSet<usize> = rows.iter().map(|row| row.line).collect();
    let unchanged = snapshot.source == text;
    let spans: Vec<_> = if unchanged {
        Vec::new()
    } else {
        line_spans(text).collect()
    };
    let duplicates = if unchanged {
        HashSet::new()
    } else {
        ambiguous_lines(text)
    };
    let current: Vec<_> = line_spans(text).collect();
    for calc in ai_calcs {
        if covered.contains(&calc.line)
            || calc.formula.trim().is_empty()
            || calc.display.trim().is_empty()
        {
            continue;
        }
        let Some(original) = snapshot.lines.get(&calc.line) else {
            continue;
        };
        let Some(span) = (if unchanged {
            Some(original)
        } else {
            spans.get(calc.line)
        }) else {
            continue;
        };
        let trimmed_line = text[span.clone()].trim_end();
        if trimmed_line.is_empty() {
            continue;
        }
        let line_changed = snapshot.source[original.clone()].trim() != trimmed_line.trim();
        if !unchanged
            && (snapshot.ambiguous.contains(&calc.line) || duplicates.contains(trimmed_line.trim()))
        {
            continue;
        }
        // A changed anchor may show pending only if the edit is confined to that line.
        if line_changed
            && (!ai_pending
                || snapshot.source[..original.start] != text[..span.start]
                || snapshot.source[original.end..] != text[span.end..])
        {
            continue;
        }
        let display = if line_changed
            || (!unchanged && (calc.expr.is_none() || calc.extraction_rules.is_empty()))
        {
            None
        } else if calc.expr.is_some() {
            evaluate_inline_calc(text, calc)
        } else {
            Some(calc.display.clone())
        };
        let (display, is_loading) = match display {
            Some(display) => (display, false),
            None if ai_pending => ("Updating…".to_owned(), true),
            None => continue,
        };
        let (line, trimmed_line, span, is_section_total) =
            match section_result_line(text, &current, calc) {
                Some(line) if covered.contains(&line) => continue,
                Some(line) => {
                    let span = current[line].clone();
                    (line, text[span.clone()].trim_end(), span, true)
                }
                None => (calc.line, trimmed_line, span.clone(), false),
            };
        let anchor_byte = span.start + trimmed_line.len();
        let ends_with_equals = trimmed_line.ends_with('=') || line_ends_with_prompt(trimmed_line);
        covered.insert(line);
        rows.push(AnnotationRow {
            line,
            anchor_byte,
            kind: calc.kind,
            expression: calc.formula.clone(),
            display,
            is_error: false,
            ends_with_equals,
            is_ai: true,
            is_section_total,
            is_loading,
            context_block: None,
        });
    }
    rows.sort_by_key(|row| row.line);
    rows
}

/// AI sums are sometimes anchored to the label that introduces a list ("Costos fijos") instead
/// of the list. A result on a line without numbers moves to the last line of the section below
/// it holding one of the formula's numbers (any number when the formula has none).
fn section_result_line(
    text: &str,
    spans: &[Range<usize>],
    calc: &CompiledInlineCalc,
) -> Option<usize> {
    let line_at = |index: usize| text[spans[index].clone()].trim();
    // A line ending in "=" asks for its own result ("Per person: total / travelers =").
    if !matches!(calc.kind, InlineCalcKind::Equality)
        || calc.line >= spans.len()
        || line_at(calc.line).contains(|c: char| c.is_ascii_digit())
        || line_at(calc.line).ends_with('=')
    {
        return None;
    }
    let wanted = number_tokens(&calc.formula);
    let (mut any, mut matching, mut in_section) = (None, None, false);
    for index in calc.line + 1..spans.len() {
        let line = line_at(index);
        if line.is_empty() {
            if in_section {
                break;
            }
            continue;
        }
        if line.starts_with('#') {
            break;
        }
        in_section = true;
        let numbers = number_tokens(line);
        if numbers.is_empty() {
            continue;
        }
        any = Some(index);
        if numbers.iter().any(|number| wanted.contains(number)) {
            matching = Some(index);
        }
    }
    if wanted.is_empty() { any } else { matching }
}

fn number_tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .map(|token| token.trim_matches(['.', ',']))
        .filter(|token| !token.is_empty())
        .collect()
}

fn evaluate_inline_calc(text: &str, calc: &CompiledInlineCalc) -> Option<String> {
    let expr = calc.expr.as_ref()?;
    let mut vars = extract_note_key_values(text);
    vars.extend(extract_vars(text, &calc.extraction_rules));
    let ctx = EvalContext {
        vars,
        ..Default::default()
    };
    match eval_expr(expr, &ctx).ok()? {
        EvalValue::Number(n) if n.is_finite() => {
            if calc.value.is_some_and(|orig| (orig - n).abs() <= 1e-9) {
                Some(calc.display.clone())
            } else {
                Some(format_like_template(n, &calc.display))
            }
        }
        EvalValue::Text(s) if !s.trim().is_empty() => Some(s),
        EvalValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A title or preview line as the reader sees it: inline Markdown marks (`~~`, `**`, `` ` ``,
/// links) dropped, keeping their text.
pub(crate) fn plain_inline(text: &str) -> String {
    notes_domain::runs_plain_text(&notes_domain::parse_inline_markdown(text))
}

fn title_from_markdown(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| plain_inline(line.trim().trim_start_matches('#').trim()))
        .find(|title| !title.trim().is_empty())
        .map_or_else(
            || "Untitled".to_owned(),
            |title| title.trim().chars().take(100).collect(),
        )
}

pub(crate) fn preview_from_markdown(markdown: &str) -> String {
    markdown
        .lines()
        .filter(|line| !line.trim().is_empty())
        .nth(1)
        .map(|line| plain_inline(line.trim().trim_start_matches(['#', '-', '*', '>']).trim()))
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.trim().chars().take(80).collect())
        .unwrap_or_default()
}

/// A computed number as a reader sees it: rounded to 2 decimals (4 below 1, so small
/// quantities like 0.0035 keep their meaning), trailing zeros dropped. `891.79548156956`
/// shows as `891.8`; integers stay integers.
pub fn display_number(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let decimals = if value.abs() >= 1.0 { 2 } else { 4 };
    let text = format!("{value:.decimals$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

pub fn scalar(value: &EvalValue) -> String {
    match value {
        EvalValue::Null => "—".into(),
        EvalValue::Bool(value) => value.to_string(),
        EvalValue::Number(value) => display_number(*value),
        EvalValue::Text(value) => value.clone(),
        EvalValue::List(items) => items.iter().map(scalar).collect::<Vec<_>>().join(", "),
        EvalValue::Record(fields) => fields
            .iter()
            .map(|(k, v)| format!("{k}: {}", scalar(v)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn summary(view: &EvaluatedView) -> String {
    match view {
        EvaluatedView::Stack { children, .. } => children
            .iter()
            .map(summary)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        EvaluatedView::Metric { label, value, unit } => format!(
            "{label}: {} {}",
            scalar(value),
            unit.as_deref().unwrap_or("")
        )
        .trim_end()
        .into(),
        EvaluatedView::GroupedList { groups } => groups
            .iter()
            .map(|(group, items)| {
                format!(
                    "**{group}**\n{}",
                    items
                        .iter()
                        .map(|item| format!("- {}", scalar(item)))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        EvaluatedView::Table { columns, rows } => {
            let header = columns
                .iter()
                .map(|column| column.label.as_str())
                .collect::<Vec<_>>()
                .join(" | ");
            let divider = vec!["---"; columns.len()].join(" | ");
            let rows = rows
                .iter()
                .map(|row| {
                    format!(
                        "| {} |",
                        row.iter().map(scalar).collect::<Vec<_>>().join(" | ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("| {header} |\n| {divider} |\n{rows}")
        }
        EvaluatedView::Checklist { items } => items
            .iter()
            .map(|item| format!("- [{}] {}", if item.checked { "x" } else { " " }, item.text))
            .collect::<Vec<_>>()
            .join("\n"),
        EvaluatedView::SimpleChart { title, points, .. } => format!(
            "**{title}**\n{}",
            points
                .iter()
                .map(|(name, value)| format!("- {name}: {value}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_regressions {
    use super::*;
    use notes_domain::{Expr, ExtractionRule};

    fn ratio() -> [CompiledInlineCalc; 1] {
        [CompiledInlineCalc {
            line: 2,
            kind: InlineCalcKind::Equality,
            formula: "100 / count".into(),
            display: "50".into(),
            value: Some(50.0),
            extraction_rules: vec![ExtractionRule::KeyValueNumbers {
                pattern: String::new(),
                output_var: "items".into(),
            }],
            expr: Some(Expr::Div(
                Box::new(Expr::Number(100.0)),
                Box::new(Expr::Sum(Box::new(Expr::Var("items".into())))),
            )),
        }]
    }

    #[test]
    fn failed_inline_calculation_never_shows_the_old_value() {
        let calcs = ratio();
        let original = "Inventory\nCount: 2\nPer item:";
        let snapshots = capture_line_snapshots(original, &calcs);
        assert_eq!(
            merged_annotations(original, &calcs, &snapshots, false)[0].display,
            "50"
        );
        assert!(
            merged_annotations("Inventory\nCount: 0\nPer item:", &calcs, &snapshots, false)
                .is_empty()
        );
    }

    #[test]
    fn moved_inline_calculation_never_anchors_to_the_line_in_its_old_slot() {
        let calcs = ratio();
        let snapshots = capture_line_snapshots("Inventory\nCount: 2\nPer item:", &calcs);
        let updated =
            merged_annotations("Inventory\nCount: 4\nPer item:", &calcs, &snapshots, false);
        assert_eq!(updated[0].display, "25");
        let moved = "Inventory\nCount: 4\nUnrelated text\nPer item:";
        assert!(merged_annotations(moved, &calcs, &snapshots, true).is_empty());
        let ambiguous = "Inventory\nCount: 4\nPer item:\nPer item:";
        assert!(merged_annotations(ambiguous, &calcs, &snapshots, true).is_empty());
    }

    #[test]
    fn frozen_inline_calculation_hides_when_any_source_input_changes() {
        let mut calcs = ratio();
        calcs[0].expr = None;
        let original = "Inventory\nCount: 2\nPer item:";
        let snapshots = capture_line_snapshots(original, &calcs);
        assert_eq!(
            merged_annotations(original, &calcs, &snapshots, false)[0].display,
            "50"
        );
        assert!(
            merged_annotations("Inventory\nCount: 4\nPer item:", &calcs, &snapshots, false)
                .is_empty()
        );
    }

    #[test]
    fn control_changes_do_not_refresh_edges_or_clear_filters() {
        let (mut app, id) = app_with_active_view();
        app.filters.insert("items".into(), "apple".into());
        app.live_edges.remove(&id);

        app.control("count".into(), ControlValue::Number(2.0))
            .unwrap();
        assert_eq!(
            app.view.as_ref().unwrap().controls_state["count"],
            ControlValue::Number(2.0)
        );
        assert!(!app.live_edges.contains_key(&id));
        app.reset_controls().unwrap();
        assert!(app.view.as_ref().unwrap().controls_state.is_empty());
        assert!(!app.live_edges.contains_key(&id));
        assert_eq!(app.filters["items"], "apple");
    }

    fn app_with_active_view() -> (Desktop, NoteId) {
        let mut app = Desktop::new(SqliteNoteStore::open(":memory:").unwrap()).unwrap();
        app.create().unwrap();
        let note = app.note.as_ref().unwrap();
        let notes_ai::CompileOutcome::Compiled(spec) = compiler(Default::default())
            .compile_view_spec(note, "total", None, &[])
            .unwrap()
        else {
            panic!("expected a compiled view");
        };
        let id = note.id;
        app.install(spec).unwrap();
        (app, id)
    }

    #[test]
    fn scenario_evaluates_source_and_linked_controls_without_changing_the_note_or_view() {
        use notes_domain::{LayoutDirection, ViewPrimitive};

        let (mut app, id) = app_with_active_view();
        app.edit("Count = 2".into()).unwrap();
        let mut spec = app.view.clone().unwrap();
        spec.extraction_rules = vec![ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "counts".into(),
        }];
        spec.primitive = ViewPrimitive::Stack {
            direction: LayoutDirection::Vertical,
            children: vec![
                ViewPrimitive::Slider {
                    id: "count".into(),
                    label: "Count".into(),
                    min: 1.0,
                    max: 10.0,
                    step: 1.0,
                    default_value: 1.0,
                    bind: None,
                },
                ViewPrimitive::Metric {
                    label: "Result".into(),
                    value: Expr::Add(
                        Box::new(Expr::Add(
                            Box::new(Expr::Sum(Box::new(Expr::Var("counts".into())))),
                            Box::new(Expr::Control("count".into())),
                        )),
                        Box::new(Expr::Control("extra".into())),
                    ),
                    unit: None,
                },
                ViewPrimitive::Slider {
                    id: "extra".into(),
                    label: "Extra".into(),
                    min: 1.0,
                    max: 10.0,
                    step: 1.0,
                    default_value: 1.0,
                    bind: None,
                },
            ],
        };
        app.install(spec).unwrap();
        app.pin(true).unwrap();
        let expected_live = app.evaluated().unwrap();
        let preview = app
            .evaluated_preview(
                "Count = 7",
                [("extra".into(), ControlValue::Number(3.0))].into(),
            )
            .unwrap();
        let result = |view| match view {
            EvaluatedView::Stack { children, .. } => match &children[1] {
                EvaluatedView::Metric { value, .. } => value.clone(),
                other => panic!("expected metric, got {other:?}"),
            },
            other => panic!("expected stack, got {other:?}"),
        };
        assert_eq!(result(expected_live.clone()), EvalValue::Number(5.0));
        assert_eq!(result(preview), EvalValue::Number(17.0));
        assert_eq!(app.evaluated().unwrap(), expected_live);
        assert_eq!(app.note.as_ref().unwrap().markdown, "Count = 2");
        assert_eq!(app.store.get(id).unwrap().unwrap().markdown, "Count = 2");
        assert!(
            app.store.list_pinned_views(id).unwrap()[0]
                .controls_state
                .is_empty()
        );
        assert!(!app.is_dirty());
    }

    #[test]
    fn pinned_control_preview_persists_only_the_final_value() {
        let (mut app, id) = app_with_active_view();
        app.pin(true).unwrap();
        app.stage_control("count".into(), ControlValue::Number(2.0))
            .unwrap();
        app.stage_control("count".into(), ControlValue::Number(3.0))
            .unwrap();
        assert_eq!(
            app.view.as_ref().unwrap().controls_state["count"],
            ControlValue::Number(3.0)
        );
        assert!(
            app.store.list_pinned_views(id).unwrap()[0]
                .controls_state
                .is_empty()
        );

        app.flush_controls().unwrap();
        assert_eq!(
            app.store.list_pinned_views(id).unwrap()[0].controls_state["count"],
            ControlValue::Number(3.0)
        );

        app.stage_control("count".into(), ControlValue::Number(4.0))
            .unwrap();
        app.open(id).unwrap();
        assert_eq!(
            app.view.as_ref().unwrap().controls_state["count"],
            ControlValue::Number(4.0)
        );
        app.reset_controls().unwrap();
        assert!(
            app.store.list_pinned_views(id).unwrap()[0]
                .controls_state
                .is_empty()
        );
    }
}

#[cfg(test)]
mod display_number_tests {
    use super::display_number;

    #[test]
    fn view_numbers_round_instead_of_showing_float_noise() {
        assert_eq!(display_number(891.79548156956), "891.8");
        assert_eq!(display_number(579.6670630202141), "579.67");
        assert_eq!(display_number(1500.0), "1500");
        assert_eq!(display_number(0.1 + 0.2), "0.3");
        assert_eq!(display_number(0.0035), "0.0035");
        assert_eq!(display_number(-0.00001), "0");
        assert_eq!(display_number(-12.345), "-12.35");
    }
}
