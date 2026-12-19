mod block_editor;
mod code;
mod context_menu;
mod derived;
pub mod icons;
mod inline;
mod live;
mod settings;
mod sidebar;
pub mod theme;
mod writing;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    time::Duration,
};

use gpui::{
    Animation, AnimationExt as _, App, AppContext, Bounds, Context, Entity, EntityInputHandler,
    KeyDownEvent, MouseButton, Pixels, SharedString, Subscription, Task, Transformation, Window,
    WindowControlArea, div, percentage, point, prelude::*, px, size,
};
use gpui_component::{
    InteractiveElementExt as _, RopeExt as _, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::{Enter, Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use notes_ai::{AiError, CompileOutcome};
use notes_domain::{
    AiRoutingConfig, CompiledInlineCalc, FolderId, InlineCalcKind, Note, NoteId, ProactiveAnalysis,
    ProviderConfig, Suggestion, TaskCategory, ViewSpec, ViewSpecId,
};
use notes_runner::CodeBlock;
use notes_storage::NoteCandidate;

use crate::app_state::{
    AnnotationRow, Desktop, InlineCalcSnapshot, Result, block_annotations, capture_line_snapshots,
    compiler,
};
use context_menu::{ContextMenuState, ContextMenuTarget};
use sidebar::FolderDraftMode;

type InputEntity = Entity<InputState>;

const EDITOR_PAD_X: f32 = 26.0;
const EDITOR_PAD_Y: f32 = 8.0;
const ANNOTATION_GAP_X: f32 = 12.0;
const ANALYSIS_HISTORY_LIMIT: usize = 8;

struct CachedAnnotation {
    row: AnnotationRow,
    utf16: usize,
    label: String,
}

struct AnnotationCache {
    pending: bool,
    rows: Vec<CachedAnnotation>,
}

struct CachedAnalysis {
    note_id: NoteId,
    markdown: String,
    settings: AiRoutingConfig,
    analysis: ProactiveAnalysis,
}

struct EditorDocCache {
    note_id: NoteId,
    markdown_hash: u64,
    view_id: Option<ViewSpecId>,
    selection: Option<Range<usize>>,
    drifted: bool,
    local_suggestions: Vec<Suggestion>,
    code_blocks: Vec<CodeBlock>,
}

struct SplitCanvas {
    anchor_line: usize,
    top: InputEntity,
    bottom: InputEntity,
    _subs: Vec<Subscription>,
}

struct PositionedAnnotation {
    line: usize,
    left: Pixels,
    top: Pixels,
    height: Pixels,
    kind: InlineCalcKind,
    label: String,
    expression: String,
    display: String,
    is_error: bool,
    is_ai: bool,
    is_loading: bool,
}

pub(super) enum Job {
    Analyze(Option<Range<usize>>),
    Compile {
        intent: String,
        selection: Option<Range<usize>>,
        candidates: Vec<(NoteId, String)>,
    },
    Revise {
        view: Box<ViewSpec>,
        instruction: Option<String>,
        debounce: bool,
    },
}

enum JobResult {
    View(Box<ViewSpec>),
    Choice(Box<Choice>),
    Analysis(ProactiveAnalysis),
}

struct Choice {
    intent: String,
    selection: Option<Range<usize>>,
    candidates: Vec<(NoteId, String)>,
    mention: String,
    options: Vec<(NoteId, String)>,
}

pub struct Editor {
    state: Desktop,
    blocks: block_editor::BlockEditorState,
    input: InputEntity,
    search: InputEntity,
    folder_input: InputEntity,
    ask: InputEntity,
    refine: InputEntity,
    inspector: InputEntity,
    settings: settings::Settings,
    controls: derived::Controls,
    live: live::LiveState,
    lens_mode: Option<inline::LensMode>,
    last_open_lens: inline::LensMode,
    split_canvas: Option<SplitCanvas>,
    syncing_split: bool,
    suppress_ai_reset: bool,
    syncing_controls: bool,
    selection: Option<Range<usize>>,
    links: Option<Vec<NoteCandidate>>,
    link_range: Option<Range<usize>>,
    mention_selected: usize,
    choice: Option<Choice>,
    ai_suggestions: Vec<Suggestion>,
    ai_inline_calcs: Vec<CompiledInlineCalc>,
    ai_calc_snapshots: InlineCalcSnapshot,
    analysis_history: VecDeque<CachedAnalysis>,
    annotation_cache: Option<AnnotationCache>,
    doc_cache: Option<EditorDocCache>,
    sidebar_search_cache: Option<(String, u64, Option<HashSet<NoteId>>)>,
    expanded_folders: HashSet<FolderId>,
    expanded_notes: HashSet<NoteId>,
    folder_draft: Option<FolderDraftMode>,
    context_menu: Option<ContextMenuState>,
    sidebar: bool,
    sidebar_width: f32,
    views_panel: bool,
    exact_number: Option<inline::ExactNumberEdit>,
    writing_scroll: gpui::ScrollHandle,
    inspecting: bool,
    show_settings: bool,
    annotations_dirty: bool,
    note_layout_pending: bool,
    inspected_annotation: Option<usize>,
    status: SharedString,
    code_output: HashMap<usize, (bool, SharedString)>,
    dirty_save: bool,
    save_job: Option<Task<()>>,
    job: Option<Task<()>>,
    busy: bool,
    suggest_job: Option<Task<()>>,
    suggest_busy: bool,
    last_suggested: Option<(NoteId, String)>,
    _subscriptions: Vec<Subscription>,
}

fn field(placeholder: &str, window: &mut Window, cx: &mut Context<Editor>) -> InputEntity {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.to_owned()))
}

fn report<T>(status: &mut SharedString, result: Result<T>, success: &'static str) -> Option<T> {
    match result {
        Ok(value) => {
            *status = success.into();
            Some(value)
        }
        Err(error) => {
            *status = error.to_string().into();
            None
        }
    }
}

impl Editor {
    pub fn new(state: Desktop, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blocks = block_editor::BlockEditorState::new(window, cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .placeholder("Start writing… Type @ to link a note.")
        });
        let search = field("Search", window, cx);
        let folder_input = field("Folder name", window, cx);
        let ask = field("Ask Dendrite to create a view…", window, cx);
        let refine = field("Refine this view…", window, cx);
        let inspector = cx.new(|cx| InputState::new(window, cx).multi_line(true).rows(12));
        let settings = settings::Settings::new(window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &blocks.active_input,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::Change => this.on_active_block_input_change(window, cx),
                    InputEvent::Focus | InputEvent::Blur => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(&blocks.table_input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_table_cell(window, cx);
                }
            }),
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.edit(window, cx);
                }
            }),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&folder_input, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.commit_folder_draft(cx);
                }
            }),
            cx.subscribe_in(&ask, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.generate(window, cx);
                }
            }),
            cx.subscribe_in(&refine, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.refine(window, cx);
                }
            }),
        ];
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            entity
                .update(cx, |editor, cx| editor.flush_editor(cx))
                .unwrap_or(true)
        });
        let mut editor = Self {
            state,
            blocks,
            input,
            search,
            folder_input,
            ask,
            refine,
            inspector,
            settings,
            controls: Default::default(),
            live: Default::default(),
            lens_mode: None,
            last_open_lens: inline::LensMode::Embedded,
            split_canvas: None,
            syncing_split: false,
            suppress_ai_reset: false,
            syncing_controls: false,
            selection: None,
            links: None,
            link_range: None,
            mention_selected: 0,
            choice: None,
            ai_suggestions: vec![],
            ai_inline_calcs: vec![],
            ai_calc_snapshots: InlineCalcSnapshot::default(),
            analysis_history: VecDeque::new(),
            annotation_cache: None,
            doc_cache: None,
            sidebar_search_cache: None,
            expanded_folders: HashSet::new(),
            expanded_notes: HashSet::new(),
            folder_draft: None,
            context_menu: None,
            sidebar: true,
            sidebar_width: theme::SIDEBAR_WIDTH,
            views_panel: false,
            exact_number: None,
            writing_scroll: gpui::ScrollHandle::new(),
            inspecting: false,
            show_settings: false,
            annotations_dirty: true,
            note_layout_pending: true,
            inspected_annotation: None,
            status: "".into(),
            code_output: HashMap::new(),
            dirty_save: false,
            save_job: None,
            job: None,
            busy: false,
            suggest_job: None,
            suggest_busy: false,
            last_suggested: None,
            _subscriptions: subscriptions,
        };
        editor.reveal_active_ancestors();
        editor.load_editor(window, cx);
        editor
    }

    fn reveal_active_ancestors(&mut self) {
        let Some(active) = self.state.note.as_ref() else {
            return;
        };
        let mut folder_cursor = active.folder_id;
        let mut seen_folders = HashSet::new();
        while let Some(fid) = folder_cursor {
            if !seen_folders.insert(fid) {
                break;
            }
            self.expanded_folders.insert(fid);
            folder_cursor = self
                .state
                .folders()
                .iter()
                .find(|f| f.id == fid)
                .and_then(|f| f.parent_id);
        }
        let mut note_cursor = active.parent_note_id;
        let mut seen_notes = HashSet::new();
        while let Some(nid) = note_cursor {
            if !seen_notes.insert(nid) {
                break;
            }
            self.expanded_notes.insert(nid);
            note_cursor = self
                .state
                .note_headers()
                .iter()
                .find(|h| h.id == nid)
                .and_then(|h| h.parent_note_id);
        }
    }

    pub(super) fn activate_view_ui(&mut self) {
        self.inspecting = false;
        self.controls.clear();
        self.discard_live_changes();
        self.lens_mode = None;
        self.last_open_lens = inline::LensMode::Embedded;
        self.split_canvas = None;
        self.doc_cache = None;
        self.views_panel = matches!(self.effective_lens_mode(), Some(inline::LensMode::Drawer));
        self.annotations_dirty = true;
    }

    fn load_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_live_changes();
        self.lens_mode = None;
        self.last_open_lens = inline::LensMode::Embedded;
        self.split_canvas = None;
        self.doc_cache = None;
        self.cancel_save_job();
        self.dirty_save = false;
        self.cancel_job();
        self.cancel_suggest_job();
        self.code_output.clear();
        self.selection = None;
        self.exact_number = None;
        self.writing_scroll = gpui::ScrollHandle::new();
        self.ai_suggestions.clear();
        self.ai_inline_calcs.clear();
        self.ai_calc_snapshots = InlineCalcSnapshot::default();
        self.analysis_history.clear();
        self.annotation_cache = None;
        self.last_suggested = None;
        self.links = None;
        self.link_range = None;
        self.mention_selected = 0;
        self.context_menu = None;
        self.annotations_dirty = true;
        self.note_layout_pending = true;
        self.inspected_annotation = None;
        self.inspecting = false;
        self.controls.clear();
        self.views_panel = matches!(self.effective_lens_mode(), Some(inline::LensMode::Drawer));
        let (text, doc) = self
            .state
            .note
            .as_ref()
            .map(|note| (note.markdown.clone(), note.resolved_document()))
            .unwrap_or_else(|| (String::new(), notes_domain::BlockDocument::empty()));
        if let Some(note_id) = self.state.note.as_ref().map(|note| note.id)
            && let Ok(Some(analysis)) = self.state.load_ai_cache(note_id, &text)
            && (!analysis.inline_calcs.is_empty() || !analysis.suggestions.is_empty())
        {
            self.remember_analysis(note_id, text.clone(), analysis);
        }
        self.blocks.load_document(doc, window, cx);
        self.syncing_split = true;
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
        self.syncing_split = false;
        self.schedule_drift(window, cx);
        self.schedule_proactive_suggest(window, cx);
        cx.notify();
    }

    fn cancel_save_job(&mut self) {
        self.save_job = None;
    }

    fn schedule_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        self.save_job = Some(cx.spawn_in(window, async move |this, cx| {
            executor.timer(Duration::from_millis(350)).await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.save_job = None;
                editor.flush_note();
                cx.notify();
            });
        }));
    }

    pub(super) fn cancel_job(&mut self) {
        self.job = None;
        self.busy = false;
        self.choice = None;
    }

    pub(super) fn cancel_suggest_job(&mut self) {
        self.suggest_job = None;
        self.suggest_busy = false;
    }

    fn install_analysis(&mut self, markdown: &str, analysis: ProactiveAnalysis) {
        self.ai_calc_snapshots = capture_line_snapshots(markdown, &analysis.inline_calcs);
        self.ai_inline_calcs = analysis.inline_calcs;
        self.ai_suggestions = analysis.suggestions;
        self.annotation_cache = None;
        self.annotations_dirty = true;
    }

    fn remember_analysis(
        &mut self,
        note_id: NoteId,
        markdown: String,
        analysis: ProactiveAnalysis,
    ) {
        self.install_analysis(&markdown, analysis.clone());
        self.last_suggested = Some((note_id, markdown.clone()));
        let settings = self.state.settings.clone();
        self.analysis_history.retain(|entry| {
            entry.note_id != note_id || entry.markdown != markdown || entry.settings != settings
        });
        self.analysis_history.push_front(CachedAnalysis {
            note_id,
            markdown,
            settings,
            analysis,
        });
        self.analysis_history.truncate(ANALYSIS_HISTORY_LIMIT);
    }

    fn restore_analysis(&mut self) {
        let Some(note) = self.state.note.as_ref() else {
            return;
        };
        if let Some(entry) = self.analysis_history.iter().find(|entry| {
            entry.note_id == note.id
                && entry.markdown == note.markdown
                && entry.settings == self.state.settings
        }) {
            let (id, markdown, analysis) = (
                entry.note_id,
                entry.markdown.clone(),
                entry.analysis.clone(),
            );
            self.install_analysis(&markdown, analysis);
            self.last_suggested = Some((id, markdown));
        }
    }

    pub(super) fn schedule_proactive_suggest(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !proactive_suggest_eligible(
            &self.state.settings,
            self.state.note.as_ref(),
            self.last_suggested.as_ref(),
        ) {
            self.cancel_suggest_job();
            return;
        }
        let Some(note) = self.state.note.clone() else {
            return;
        };
        self.cancel_suggest_job();
        let note_id = note.id;
        let note_markdown = note.markdown.clone();
        let settings = self.state.settings.clone();
        let executor = cx.background_executor().clone();
        self.suggest_job = Some(cx.spawn_in(window, async move |this, cx| {
            let debounce_ms = if settings.fast_mode { 650 } else { 1100 };
            executor.timer(Duration::from_millis(debounce_ms)).await;
            let still_current = this
                .update_in(cx, |editor, _, cx| {
                    let matches = editor.state.settings == settings
                        && job_source_matches(editor.state.note.as_ref(), note_id, &note_markdown);
                    if matches {
                        editor.suggest_busy = true;
                    } else {
                        editor.suggest_job = None;
                    }
                    cx.notify();
                    matches
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let job_settings = settings.clone();
            let (linked_candidates, linked_texts) = this
                .update_in(cx, |editor, _, _| {
                    editor.state.linked_candidates_with_texts()
                })
                .unwrap_or_default();
            let result = executor
                .spawn(async move {
                    run_job_with_candidates(
                        job_settings,
                        &note,
                        Job::Analyze(None),
                        linked_candidates,
                        linked_texts,
                    )
                })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.suggest_busy = false;
                editor.suggest_job = None;
                let matches = editor.state.settings == settings
                    && job_source_matches(editor.state.note.as_ref(), note_id, &note_markdown);
                if matches {
                    match result {
                        Ok(JobResult::Analysis(analysis)) => {
                            if !analysis.inline_calcs.is_empty() || !analysis.suggestions.is_empty()
                            {
                                let _ =
                                    editor
                                        .state
                                        .save_ai_cache(note_id, &note_markdown, &analysis);
                            }
                            editor.remember_analysis(note_id, note_markdown, analysis);
                        }
                        Err(error) => {
                            editor.status = format!("AI: {error}").into();
                        }
                        Ok(_) => {}
                    }
                }
                cx.notify();
            });
        }));
    }

    fn capture_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.input.update(cx, |input, cx| {
            let selected = input.selected_text_range(false, window, cx)?.range;
            let text = input.value();
            utf16_range(&text, selected)
        });
        let cursor = self.input.read(cx).cursor();
        if let Some(active_range) = &self.link_range
            && (cursor < active_range.start || cursor > active_range.end)
        {
            self.links = None;
            self.link_range = None;
            self.mention_selected = 0;
        }
        self.selection = range;
        cx.notify();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.syncing_split {
            return;
        }
        let text = self.input.read(cx).value();
        let Some(note) = &self.state.note else { return };
        if note.markdown == text.as_ref() {
            return;
        }
        self.exact_number = None;
        let preserve_ai = self.suppress_ai_reset;
        self.discard_live_changes();
        self.doc_cache = None;
        if !preserve_ai {
            self.cancel_job();
            self.cancel_suggest_job();
            self.ai_suggestions.clear();
        }
        self.code_output.clear();
        self.annotation_cache = None;
        self.annotations_dirty = true;
        let result = self.state.stage_edit(text.to_string());
        if report(&mut self.status, result, "Unsaved…").is_some() {
            if !preserve_ai {
                self.restore_analysis();
            } else if let Some(note_id) = self.state.note.as_ref().map(|n| n.id) {
                self.last_suggested = Some((note_id, text.to_string()));
            }
            self.dirty_save = true;
            self.schedule_save(window, cx);
            let cursor = self.input.read(cx).cursor();
            self.link_range = mention_at(&text, cursor);
            self.links = self.link_range.clone().and_then(|range| {
                report(
                    &mut self.status,
                    self.state.candidates(&text[range.start + 1..range.end]),
                    "Unsaved…",
                )
            });
            self.mention_selected = 0;
            self.schedule_drift(window, cx);
            if !preserve_ai {
                self.schedule_proactive_suggest(window, cx);
            }
        }
        self.capture_selection(window, cx);
        cx.notify();
    }

    pub(super) fn flush_editor(&mut self, cx: &App) -> bool {
        if self.finish_table_cell(cx) {
            let result = self.stage_block_document();
            if report(&mut self.status, result, "").is_none() {
                return false;
            }
        }
        self.flush_note()
    }

    fn flush_note(&mut self) -> bool {
        self.cancel_save_job();
        if report(&mut self.status, self.state.flush_controls(), "").is_none() {
            return false;
        }
        if self.dirty_save || self.state.is_dirty() {
            let ok = report(&mut self.status, self.state.flush_edit(), "Saved locally").is_some();
            if ok {
                self.dirty_save = false;
            }
            return ok;
        }
        true
    }

    fn choose_link(
        &mut self,
        candidate: NoteCandidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = format!(
            "[{}](dendrite:{})",
            candidate.title.replace(['[', ']'], ""),
            candidate.id.0
        );
        if let Some(range) = self.link_range.take() {
            let text = self.input.read(cx).value().to_string();
            if text
                .get(range.clone())
                .is_some_and(|token| token.starts_with('@'))
            {
                let utf16_start = utf8_to_utf16_offset(&text, range.start);
                let utf16_end = utf8_to_utf16_offset(&text, range.end);
                self.input.update(cx, |input, cx| {
                    input.replace_text_in_range(Some(utf16_start..utf16_end), &link, window, cx);
                });
            }
        } else {
            self.input
                .update(cx, |input, cx| input.insert(link, window, cx));
        }
        self.links = None;
        self.mention_selected = 0;
        self.edit(window, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let intent = self.ask.read(cx).value().trim().to_owned();
        if self.is_scenario() || intent.is_empty() || !self.flush_editor(cx) {
            return;
        }
        if let Some(candidates) =
            report(&mut self.status, self.state.intent_candidates(&intent), "")
        {
            self.run(
                Job::Compile {
                    intent,
                    selection: self.selection.clone(),
                    candidates,
                },
                window,
                cx,
            );
        }
    }

    pub(super) fn refine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let instruction = self.refine.read(cx).value().trim().to_owned();
        if !instruction.is_empty() {
            self.revise(Some(instruction), false, window, cx);
        }
    }

    pub(super) fn schedule_drift(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.drift() {
            self.revise(None, true, window, cx);
        }
    }

    fn revise(
        &mut self,
        instruction: Option<String>,
        debounce: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.state.view.clone() {
            self.run(
                Job::Revise {
                    view: Box::new(view),
                    instruction,
                    debounce,
                },
                window,
                cx,
            );
        }
    }

    pub(super) fn run(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.state.note.clone() else {
            return;
        };
        let note_id = note.id;
        let note_markdown = note.markdown.clone();
        self.cancel_job();
        let selected_analysis = matches!(job, Job::Analyze(Some(_)));
        if matches!(job, Job::Analyze(_)) {
            self.cancel_suggest_job();
        }
        self.busy = true;
        let settings = self.state.settings.clone();
        let (extra_candidates, extra_texts) = match &job {
            Job::Compile { candidates, .. } => (Vec::new(), self.state.candidate_texts(candidates)),
            Job::Analyze(_) => self.state.linked_candidates_with_texts(),
            Job::Revise { view, .. } => {
                let ids: Vec<(NoteId, String)> = view
                    .referenced_notes
                    .iter()
                    .map(|&id| {
                        let title = self
                            .state
                            .note_headers()
                            .iter()
                            .find(|h| h.id == id)
                            .map(|h| h.title.clone())
                            .unwrap_or_default();
                        (id, title)
                    })
                    .collect();
                let texts = self.state.candidate_texts(&ids);
                (ids, texts)
            }
        };
        let executor = cx.background_executor().clone();
        self.job = Some(cx.spawn_in(window, async move |this, cx| {
            if matches!(job, Job::Revise { debounce: true, .. }) {
                executor.timer(Duration::from_millis(600)).await;
            }
            let job_settings = settings.clone();
            let result = executor
                .spawn(async move {
                    run_job_with_candidates(job_settings, &note, job, extra_candidates, extra_texts)
                })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.busy = false;
                editor.job = None;
                if editor.state.settings != settings
                    || !job_source_matches(editor.state.note.as_ref(), note_id, &note_markdown)
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(JobResult::View(view)) => {
                        if !editor.is_scenario()
                            && report(&mut editor.status, editor.state.install(*view), "").is_some()
                        {
                            editor.activate_view_ui();
                        }
                    }
                    Ok(JobResult::Choice(choice)) => {
                        editor.choice = Some(*choice);
                        editor.views_panel = true;
                        editor.annotations_dirty = true;
                    }
                    Ok(JobResult::Analysis(analysis)) => {
                        let empty =
                            analysis.suggestions.is_empty() && analysis.inline_calcs.is_empty();
                        if empty {
                            editor.status = "No additional suggestions".into();
                        }
                        if selected_analysis {
                            editor.install_analysis(&note_markdown, analysis);
                        } else {
                            if !empty {
                                let _ =
                                    editor
                                        .state
                                        .save_ai_cache(note_id, &note_markdown, &analysis);
                            }
                            editor.remember_analysis(note_id, note_markdown, analysis);
                        }
                    }
                    Err(error) => {
                        editor.status = format!("Could not generate the view: {error}").into()
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn apply_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_editor(cx) {
            return;
        }
        if report(&mut self.status, self.state.apply(), "Applied to note").is_some() {
            self.load_editor(window, cx);
        }
    }

    pub(super) fn export_note_by_id(
        &mut self,
        id: NoteId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.note.as_ref().is_some_and(|n| n.id == id) && !self.flush_editor(cx) {
            return;
        }
        let dir = std::env::current_dir().unwrap_or_else(|_| ".".into());
        let path = cx.prompt_for_new_path(&dir, Some("Note.md"));
        cx.spawn_in(window, async move |this, cx| {
            let result = path.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(Ok(Some(path))) => {
                        report(
                            &mut this.status,
                            this.state.export(id, &path),
                            "Exported Markdown",
                        );
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => this.status = error.to_string().into(),
                    Err(_) => this.status = "Export picker closed".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn create_note_in(
        &mut self,
        folder_id: Option<FolderId>,
        parent_note_id: Option<NoteId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.flush_editor(cx)
            && report(
                &mut self.status,
                self.state.create_in(folder_id, parent_note_id),
                "",
            )
            .is_some()
        {
            if let Some(fid) = folder_id {
                self.expanded_folders.insert(fid);
            }
            if let Some(pid) = parent_note_id {
                self.expanded_notes.insert(pid);
            }
            self.show_settings = false;
            self.load_editor(window, cx);
        }
        cx.notify();
    }

    fn ensure_doc_cache(&mut self) {
        let Some(note) = self.state.note.as_ref() else {
            self.doc_cache = None;
            return;
        };
        let markdown_hash = hash_str(&note.markdown);
        let view_id = self.state.view.as_ref().map(|v| v.id);
        let valid = self.doc_cache.as_ref().is_some_and(|cache| {
            cache.note_id == note.id
                && cache.markdown_hash == markdown_hash
                && cache.view_id == view_id
                && cache.selection == self.selection
        });
        if !valid {
            let drifted = self.state.drift();
            let local_suggestions = self.state.suggestions(self.selection.clone());
            let code_blocks = self.state.code_blocks();
            self.doc_cache = Some(EditorDocCache {
                note_id: note.id,
                markdown_hash,
                view_id,
                selection: self.selection.clone(),
                drifted,
                local_suggestions,
                code_blocks,
            });
        }
    }

    pub(super) fn cached_drifted(&mut self) -> bool {
        self.ensure_doc_cache();
        self.doc_cache.as_ref().is_some_and(|cache| cache.drifted)
    }

    pub(super) fn cached_code_blocks(&mut self) -> Vec<CodeBlock> {
        self.ensure_doc_cache();
        self.doc_cache
            .as_ref()
            .map(|cache| cache.code_blocks.clone())
            .unwrap_or_default()
    }

    pub(super) fn collected_suggestions(&mut self) -> Vec<Suggestion> {
        self.ensure_doc_cache();
        let mut suggestions = self
            .doc_cache
            .as_ref()
            .map(|cache| cache.local_suggestions.clone())
            .unwrap_or_default();
        for suggestion in &self.ai_suggestions {
            let label = suggestion.label.trim();
            let duplicate = suggestions.iter().any(|item| {
                item.id == suggestion.id || item.label.trim().eq_ignore_ascii_case(label)
            });
            if !duplicate {
                suggestions.push(suggestion.clone());
            }
        }
        suggestions
    }

    pub(super) fn sync_split_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(split) = self.split_canvas.as_ref() else {
            return;
        };
        let Some(markdown) = self.state.note.as_ref().map(|n| n.markdown.clone()) else {
            return;
        };
        let Some((top_text, bottom_text, _)) = split_markdown_at_line(&markdown, split.anchor_line)
        else {
            self.split_canvas = None;
            return;
        };
        let top_entity = split.top.clone();
        let bottom_entity = split.bottom.clone();
        self.syncing_split = true;
        if top_entity.read(cx).value().as_ref() != top_text {
            top_entity.update(cx, |input, cx| input.set_value(top_text, window, cx));
        }
        if bottom_entity.read(cx).value().as_ref() != bottom_text {
            bottom_entity.update(cx, |input, cx| input.set_value(bottom_text, window, cx));
        }
        self.syncing_split = false;
    }

    fn sync_split_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(usize, usize)> {
        let mode = self.effective_lens_mode()?;
        if mode != inline::LensMode::Embedded {
            self.split_canvas = None;
            return None;
        }
        let spec = self.state.view.clone()?;
        let markdown = self.state.note.as_ref()?.markdown.clone();
        let anchor_line = {
            let model = self.live_model()?;
            inline::resolve_anchor_line(&spec, &markdown, &model.0)
        };
        let Some((top_text, bottom_text, sep_len)) = split_markdown_at_line(&markdown, anchor_line)
        else {
            self.split_canvas = None;
            return None;
        };
        let bottom_byte_offset = top_text.len() + sep_len;
        let needs_create = self.split_canvas.is_none();
        if needs_create {
            let top = cx.new(|cx| {
                let mut state = InputState::new(window, cx).auto_grow(1, 500);
                state.set_value(top_text.clone(), window, cx);
                state
            });
            let bottom = cx.new(|cx| {
                let mut state = InputState::new(window, cx).auto_grow(1, 500);
                state.set_value(bottom_text.clone(), window, cx);
                state
            });
            let top_for_sub = top.clone();
            let bottom_for_sub = bottom.clone();
            let sub_top = cx.subscribe_in(&top, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) && !this.syncing_split {
                    let top_val = top_for_sub.read(cx).value();
                    let combined = format!("{}\n{}", top_val, bottom_for_sub.read(cx).value());
                    if let Some(split) = this.split_canvas.as_mut() {
                        split.anchor_line = top_val.matches('\n').count();
                    }
                    this.syncing_split = true;
                    this.input
                        .update(cx, |input, cx| input.set_value(combined, window, cx));
                    this.syncing_split = false;
                    this.edit(window, cx);
                }
            });
            let top_for_sub2 = top.clone();
            let bottom_for_sub2 = bottom.clone();
            let sub_bottom = cx.subscribe_in(&bottom, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) && !this.syncing_split {
                    let combined = format!(
                        "{}\n{}",
                        top_for_sub2.read(cx).value(),
                        bottom_for_sub2.read(cx).value()
                    );
                    this.syncing_split = true;
                    this.input
                        .update(cx, |input, cx| input.set_value(combined, window, cx));
                    this.syncing_split = false;
                    this.edit(window, cx);
                }
            });
            self.split_canvas = Some(SplitCanvas {
                anchor_line,
                top,
                bottom,
                _subs: vec![sub_top, sub_bottom],
            });
        } else {
            if let Some(split) = self.split_canvas.as_mut() {
                split.anchor_line = anchor_line;
            }
            self.sync_split_texts(window, cx);
        }
        Some((anchor_line, bottom_byte_offset))
    }

    fn center(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note_present = self.state.note.is_some();
        let active_note_id = self.state.note.as_ref().map(|n| n.id);
        let active_note_path = active_note_id
            .map(|id| self.state.note_path(id))
            .unwrap_or_default();
        let active_note_nested = self
            .state
            .note
            .as_ref()
            .is_some_and(|n| n.folder_id.is_some() || n.parent_note_id.is_some());

        let ai_pending = self.suggest_job.is_some() || self.suggest_busy || self.busy;
        if self
            .annotation_cache
            .as_ref()
            .is_none_or(|cache| cache.pending != ai_pending)
        {
            let text = self
                .state
                .note
                .as_ref()
                .map_or("", |note| note.markdown.as_str());
            self.annotation_cache = Some(AnnotationCache {
                pending: ai_pending,
                rows: cache_annotation_offsets(
                    text,
                    self.state.note.as_ref().map_or_else(Vec::new, |note| {
                        block_annotations(
                            note,
                            &self.ai_inline_calcs,
                            &self.ai_calc_snapshots,
                            ai_pending,
                        )
                    }),
                ),
            });
        }
        let total_views_count = self.state.pinned.len() + self.collected_suggestions().len();
        #[allow(unused_variables)]
        let inline_annotations = &self.annotation_cache.as_ref().unwrap().rows;
        let cycle = self.state.cycles.first().map(|cycle| {
            let labels = cycle
                .path
                .iter()
                .map(|id| id.0.to_string().chars().take(8).collect::<String>())
                .collect::<Vec<_>>()
                .join(" → ");
            format!("Dependency cycle: {labels}")
        });
        let is_macos = cfg!(target_os = "macos");
        let left_pad = if !self.sidebar && is_macos && !window.is_fullscreen() {
            theme::MACOS_TRAFFIC_LIGHT_PAD
        } else {
            14.0
        };
        let viewport_width = window.viewport_size().width;
        let sidebar_w = if self.sidebar {
            self.sidebar_width
        } else {
            0.0
        };
        let right_w = if !self.show_settings && self.views_panel {
            theme::DRAWER_WIDTH
        } else {
            0.0
        };
        let editor_width = (viewport_width - px(sidebar_w + right_w)).max(px(320.));
        let views_panel_open = self.views_panel;
        let ai_processing = self.suggest_busy || self.busy;
        let ai_tooltip = if self.busy {
            "Generating view… Click to cancel"
        } else {
            "Analyzing note… Click to cancel"
        };
        let views_icon_color = if views_panel_open || total_views_count > 0 {
            theme::claude_warm()
        } else {
            theme::ink_secondary()
        };

        // Clean borderless 48px integrated top bar (no Link note button, no Trash button)
        let top_bar = div()
            .id("editor-header")
            .h(px(theme::TOP_BAR_HEIGHT))
            .flex_shrink_0()
            .bg(theme::canvas())
            .pl(px(left_pad))
            .pr_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .when(is_macos, |bar| {
                bar.on_double_click(|_, window, _| window.titlebar_double_click())
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .when(!self.sidebar, |left| {
                        left.child(
                            Button::new("sidebar-toggle")
                                .tooltip("Show sidebar")
                                .ghost()
                                .small()
                                .compact()
                                .size(px(28.))
                                .px_0()
                                .rounded(px(theme::RADIUS_MD))
                                .child(icons::icon_sized(
                                    icons::PANEL_LEFT,
                                    15.5,
                                    theme::ink_secondary(),
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sidebar = true;
                                    this.annotations_dirty = true;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("settings-toggle")
                                .ghost()
                                .small()
                                .compact()
                                .size(px(28.))
                                .px_0()
                                .rounded(px(theme::RADIUS_MD))
                                .tooltip("Settings")
                                .child(icons::icon_sized(icons::SETTINGS, 15.0, theme::ink_muted()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_settings(window, cx)
                                })),
                        )
                    })
                    .when(
                        !self.show_settings && !active_note_path.is_empty(),
                        |left| {
                            left.child(
                                div()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .text_color(theme::ink_muted())
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(active_note_path),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .id("editor-title-drag")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Drag)
                    .when_some(cycle, |mid, message| {
                        mid.child(
                            div()
                                .bg(theme::tint_danger())
                                .text_color(theme::danger())
                                .rounded(px(theme::RADIUS_PILL))
                                .px_2p5()
                                .py_0p5()
                                .text_xs()
                                .font_medium()
                                .truncate()
                                .child(message),
                        )
                    }),
            )
            .when_some(
                active_note_id.filter(|_| !self.show_settings),
                |bar, note_id| {
                    bar.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .when(ai_processing, |right| {
                                right.child(
                                    div()
                                        .id("ai-processing-indicator")
                                        .size(px(28.))
                                        .rounded(px(theme::RADIUS_MD))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::sidebar_hover()))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(ai_tooltip).build(window, cx)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_job();
                                            this.cancel_suggest_job();
                                            cx.notify();
                                        }))
                                        .child(ai_loader_emblem()),
                                )
                            })
                            .child(
                                Button::new("views-panel-toggle")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .when(total_views_count == 0, |b| b.size(px(28.)).px_0())
                                    .when(total_views_count > 0, |b| b.h(px(28.)).px_2())
                                    .rounded(px(theme::RADIUS_MD))
                                    .when(views_panel_open, |b| b.bg(theme::sidebar_active()))
                                    .tooltip("Ask Dendrite & views")
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(icons::icon_sized(
                                                icons::SPARKLES,
                                                15.0,
                                                views_icon_color,
                                            ))
                                            .when(total_views_count > 0, |row| {
                                                row.child(
                                                    div()
                                                        .text_xs()
                                                        .font_medium()
                                                        .text_color(theme::claude_warm())
                                                        .child(total_views_count.to_string()),
                                                )
                                            }),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.views_panel = !this.views_panel;
                                        this.annotations_dirty = true;
                                        if this.views_panel {
                                            this.ask
                                                .update(cx, |input, cx| input.focus(window, cx));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("note-actions-menu")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .size(px(28.))
                                    .px_0()
                                    .rounded(px(theme::RADIUS_MD))
                                    .tooltip("Note actions")
                                    .child(icons::icon_sized(
                                        icons::MORE_HORIZONTAL,
                                        16.0,
                                        theme::ink_secondary(),
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let pos = point(
                                            (viewport_width - px(right_w) - px(216.)).max(px(12.)),
                                            px(theme::TOP_BAR_HEIGHT - 6.),
                                        );
                                        this.open_context_menu(
                                            pos,
                                            ContextMenuTarget::Note {
                                                id: note_id,
                                                is_nested: active_note_nested,
                                            },
                                            cx,
                                        );
                                    })),
                            ),
                    )
                },
            );

        let mut root = div()
            .id("editor-pane")
            .relative()
            .min_w_0()
            .flex_1()
            .h_full()
            .bg(theme::canvas())
            .flex()
            .flex_col()
            .child(top_bar)
            .when(!self.sidebar, |pane| {
                pane.child(self.collapsed_edge_handle(cx))
            });

        if self.show_settings {
            return root.child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.settings_panel(cx)),
            );
        }

        if !note_present {
            return root.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .px_6()
                    .child(
                        div()
                            .font_family(SharedString::from(theme::FONT_SERIF))
                            .text_size(px(34.))
                            .line_height(px(40.))
                            .text_color(theme::ink())
                            .child("Dendrite"),
                    )
                    .child(
                        div()
                            .text_size(px(14.5))
                            .text_color(theme::ink_muted())
                            .child("Write plain notes that compute and project live views."),
                    )
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("empty-new")
                                    .label("+ New note")
                                    .primary()
                                    .small()
                                    .rounded(px(theme::RADIUS_MD))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_note_in(None, None, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("empty-new-folder")
                                    .label("New folder")
                                    .custom(theme::subtle_button(cx))
                                    .small()
                                    .rounded(px(theme::RADIUS_MD))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.sidebar = true;
                                        this.start_create_folder(None, window, cx);
                                    })),
                            ),
                    ),
            );
        }

        let status_banner = status_is_error(&self.status).then(|| self.status.clone());
        if let Some(err_message) = status_banner {
            root = root.child(
                div()
                    .id("status-error-banner")
                    .mx_4()
                    .mb_1()
                    .px_3()
                    .py_1p5()
                    .rounded(px(theme::RADIUS_MD))
                    .bg(theme::tint_danger())
                    .border_1()
                    .border_color(theme::danger().opacity(0.3))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::danger())
                            .truncate()
                            .child(err_message),
                    )
                    .child(
                        Button::new("dismiss-status-error")
                            .label("Dismiss")
                            .ghost()
                            .xsmall()
                            .compact()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.status = "".into();
                                cx.notify();
                            })),
                    ),
            );
        }
        return root.child(self.render_block_editor(editor_width, window, cx));

        #[allow(unreachable_code)]
        let note_layout_pending = self.note_layout_pending;
        if self.annotations_dirty || self.note_layout_pending {
            self.annotations_dirty = false;
            self.note_layout_pending = false;
            let entity = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = entity.update(cx, |_, cx| cx.notify());
            });
        }

        let positioned_annotations: Vec<PositionedAnnotation> = if inline_annotations.is_empty() {
            Vec::new()
        } else {
            self.input.update(cx, |input, cx| {
                let Some(origin_bounds) =
                    input.bounds_for_range(0..0, Bounds::default(), window, cx)
                else {
                    return Vec::new();
                };
                let visible_top = origin_bounds.origin.y;
                inline_annotations
                    .iter()
                    .filter_map(|CachedAnnotation { row, utf16, label }| {
                        let bounds = input.bounds_for_range(
                            *utf16..*utf16,
                            Bounds::default(),
                            window,
                            cx,
                        )?;
                        if bounds.origin.x <= px(0.) {
                            return None;
                        }
                        let top = px(EDITOR_PAD_Y) + (bounds.origin.y - visible_top);
                        let left = px(EDITOR_PAD_X) + bounds.origin.x + px(ANNOTATION_GAP_X);
                        Some(PositionedAnnotation {
                            line: row.line,
                            left,
                            top,
                            height: bounds.size.height,
                            kind: row.kind,
                            label: label.clone(),
                            expression: row.expression.clone(),
                            display: row.display.clone(),
                            is_error: row.is_error,
                            is_ai: row.is_ai,
                            is_loading: row.is_loading,
                        })
                    })
                    .collect()
            })
        };

        let mention_anchor =
            self.links
                .as_ref()
                .zip(self.link_range.as_ref())
                .and_then(|(_, range)| {
                    self.input.update(cx, |input, cx| {
                        let origin_bounds =
                            input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
                        let utf16_start = input.text().offset_to_offset_utf16(range.start);
                        let bounds = input.bounds_for_range(
                            utf16_start..utf16_start,
                            Bounds::default(),
                            window,
                            cx,
                        )?;
                        let visible_top = origin_bounds.origin.y;
                        let line_top = px(EDITOR_PAD_Y) + (bounds.origin.y - visible_top);
                        let below_top = line_top + bounds.size.height + px(6.);
                        let editor_height =
                            window.viewport_size().height - px(theme::TOP_BAR_HEIGHT + 24.);
                        let top = if below_top + px(220.) > editor_height && line_top > px(220.) {
                            line_top - px(226.)
                        } else {
                            below_top
                        };
                        let max_left = (editor_width - px(296.0)).max(px(EDITOR_PAD_X));
                        let left =
                            (px(EDITOR_PAD_X) + bounds.origin.x).clamp(px(EDITOR_PAD_X), max_left);
                        Some((left, top))
                    })
                });

        if let Some(target_line) = self.inspected_annotation
            && positioned_annotations
                .iter()
                .any(|pill| pill.line == target_line && pill.is_loading)
        {
            self.inspected_annotation = None;
        }

        let inspected_popover = self.inspected_annotation.and_then(|target_line| {
            positioned_annotations
                .iter()
                .find(|pill| pill.line == target_line && !pill.is_loading)
                .map(|pill| {
                    let max_left = (editor_width - px(368.0)).max(px(EDITOR_PAD_X));
                    let left = pill.left.clamp(px(EDITOR_PAD_X), max_left);
                    let top = pill.top + pill.height + px(6.);
                    (
                        left,
                        top,
                        pill.kind,
                        target_line,
                        pill.expression.clone(),
                        pill.display.clone(),
                        pill.is_error,
                        pill.is_ai,
                    )
                })
        });

        let mention_popover = self.links.clone().map(|links| {
            let (left, top) = mention_anchor.unwrap_or((px(EDITOR_PAD_X), px(EDITOR_PAD_Y + 28.)));
            let selected = if links.is_empty() {
                0
            } else {
                self.mention_selected.min(links.len() - 1)
            };
            let rows: Vec<_> = links
                .into_iter()
                .enumerate()
                .map(|(idx, candidate)| {
                    let folder = self.state.note_folder_name(candidate.id);
                    (idx, idx == selected, candidate, folder)
                })
                .collect();
            (left, top, rows)
        });

        let status_banner = status_is_error(&self.status).then(|| self.status.clone());
        let split_info = self.sync_split_canvas(window, cx);
        let selection_tools = if let Some(split) = &self.split_canvas {
            self.selection_tools(&split.top, window, cx)
                .or_else(|| self.selection_tools(&split.bottom, window, cx))
        } else {
            self.selection_tools(&self.input, window, cx)
        };
        if let Some(prompt) = self.exact_number_prompt(cx) {
            root = root.child(prompt);
        }
        if let Some(tools) = selection_tools {
            root = root.child(tools);
        }
        let floating_anchor = if self.effective_lens_mode() == Some(inline::LensMode::Floating) {
            let spec = self.state.view.clone();
            let md = self.state.note.as_ref().map(|n| n.markdown.clone());
            spec.zip(md).and_then(|(spec, md)| {
                let anchor_line = {
                    let model = self.live_model()?;
                    inline::resolve_anchor_line(&spec, &md, &model.0)
                };
                self.input.update(cx, |input, cx| {
                    let origin = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
                    let rope = input.text();
                    let line_start = rope.line_start_offset(anchor_line);
                    let u16_pos = rope.offset_to_offset_utf16(line_start);
                    let bounds =
                        input.bounds_for_range(u16_pos..u16_pos, Bounds::default(), window, cx)?;
                    let top = px(EDITOR_PAD_Y) + (bounds.origin.y - origin.origin.y);
                    Some((px(EDITOR_PAD_X), top, bounds.size.height))
                })
            })
        } else {
            None
        };
        let floating_card = floating_anchor
            .and_then(|pos| self.render_floating_view(editor_width, pos, window, cx));
        let embedded_card = self.render_embedded_view(window, cx);

        let mut canvas = if let (Some((anchor_line, bottom_byte_offset)), Some(split)) =
            (split_info, self.split_canvas.as_ref())
        {
            let top_entity = split.top.clone();
            let bottom_entity = split.bottom.clone();
            let cached_rows = &self.annotation_cache.as_ref().unwrap().rows;
            let top_rows: Vec<&CachedAnnotation> = cached_rows
                .iter()
                .filter(|c| c.row.line <= anchor_line)
                .collect();
            let top_positioned =
                position_annotations_in_input(&top_entity, &top_rows, 0, window, cx);
            let bottom_rows: Vec<&CachedAnnotation> = cached_rows
                .iter()
                .filter(|c| c.row.line > anchor_line)
                .collect();
            let bottom_positioned = position_annotations_in_input(
                &bottom_entity,
                &bottom_rows,
                bottom_byte_offset,
                window,
                cx,
            );
            let top_micro = self.render_numeric_overlay_for_input(
                &top_entity,
                0,
                editor_width,
                &top_positioned,
                window,
                cx,
            );
            let bottom_micro = self.render_numeric_overlay_for_input(
                &bottom_entity,
                anchor_line + 1,
                editor_width,
                &bottom_positioned,
                window,
                cx,
            );
            let top_diffs = self.render_what_if_diff_pills(
                &top_entity,
                0,
                top_micro.is_some(),
                &top_positioned,
                window,
                cx,
            );
            let bottom_diffs = self.render_what_if_diff_pills(
                &bottom_entity,
                anchor_line + 1,
                bottom_micro.is_some(),
                &bottom_positioned,
                window,
                cx,
            );
            let top_marks = self.writing_marks(&top_entity, 0, window, cx);
            let bottom_marks = self.writing_marks(&bottom_entity, anchor_line + 1, window, cx);
            let top_for_enter = top_entity.clone();
            let bottom_for_enter = bottom_entity.clone();
            let top_for_key = top_entity.clone();
            let bottom_for_key = bottom_entity.clone();
            let top_for_key2 = top_entity.clone();
            let bottom_for_key2 = bottom_entity.clone();
            let mut scroll = div()
                .id("writing-canvas")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&self.writing_scroll)
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("markdown-top")
                        .relative()
                        .w_full()
                        .flex_shrink_0()
                        .capture_action(cx.listener(move |this, event: &Enter, window, cx| {
                            this.continue_list(&top_for_enter, 0, event, window, cx);
                        }))
                        .capture_key_down(cx.listener(
                            move |_, event: &KeyDownEvent, window, cx| {
                                if event.keystroke.key == "down" {
                                    let at_last = {
                                        let input = top_for_key.read(cx);
                                        let rope = input.text();
                                        let cur_row = rope.offset_to_point(input.cursor()).row;
                                        let end_row = rope.offset_to_point(rope.len()).row;
                                        cur_row >= end_row
                                    };
                                    if at_last {
                                        bottom_for_key.update(cx, |b, cx| {
                                            b.set_cursor_position(
                                                gpui_component::input::Position::new(0, 0),
                                                window,
                                                cx,
                                            );
                                            b.focus(window, cx);
                                        });
                                        cx.stop_propagation();
                                        window.prevent_default();
                                    }
                                }
                            },
                        ))
                        .child(
                            Input::new(&top_entity)
                                .appearance(false)
                                .px(px(EDITOR_PAD_X))
                                .py(px(EDITOR_PAD_Y)),
                        )
                        .on_key_up(cx.listener(|_, _, _, cx| cx.notify()))
                        .on_mouse_up(MouseButton::Left, cx.listener(|_, _, _, cx| cx.notify()))
                        .child(top_marks)
                        .when(!top_positioned.is_empty(), |wrap| {
                            wrap.child(render_split_annotation_pills(top_positioned, cx))
                        })
                        .when_some(top_diffs, |wrap, pills| wrap.child(pills))
                        .when_some(top_micro, |wrap, overlay| wrap.child(overlay)),
                );
            if let Some(card) = embedded_card {
                scroll = scroll.child(card);
            }
            scroll.child(
                div()
                    .id("markdown-bottom")
                    .relative()
                    .w_full()
                    .flex_shrink_0()
                    .capture_action(cx.listener(move |this, event: &Enter, window, cx| {
                        this.continue_list(&bottom_for_enter, anchor_line + 1, event, window, cx);
                    }))
                    .capture_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "up" {
                            let at_first = {
                                let input = bottom_for_key2.read(cx);
                                input.text().offset_to_point(input.cursor()).row == 0
                            };
                            if at_first {
                                top_for_key2.update(cx, |t, cx| {
                                    let end_pt = t.text().offset_to_point(t.text().len());
                                    t.set_cursor_position(
                                        gpui_component::input::Position::new(
                                            end_pt.row as u32,
                                            end_pt.column as u32,
                                        ),
                                        window,
                                        cx,
                                    );
                                    t.focus(window, cx);
                                });
                                cx.stop_propagation();
                                window.prevent_default();
                            }
                        }
                    }))
                    .child(
                        Input::new(&bottom_entity)
                            .appearance(false)
                            .px(px(EDITOR_PAD_X))
                            .py(px(EDITOR_PAD_Y)),
                    )
                    .on_key_up(cx.listener(|_, _, _, cx| cx.notify()))
                    .on_mouse_up(MouseButton::Left, cx.listener(|_, _, _, cx| cx.notify()))
                    .child(bottom_marks)
                    .when(!bottom_positioned.is_empty(), |wrap| {
                        wrap.child(render_split_annotation_pills(bottom_positioned, cx))
                    })
                    .when_some(bottom_diffs, |wrap, pills| wrap.child(pills))
                    .when_some(bottom_micro, |wrap, overlay| wrap.child(overlay)),
            )
        } else {
            let input_entity = self.input.clone();
            let micro = self.render_numeric_overlay_for_input(
                &input_entity,
                0,
                editor_width,
                &positioned_annotations,
                window,
                cx,
            );
            let diff_pills = self.render_what_if_diff_pills(
                &input_entity,
                0,
                micro.is_some(),
                &positioned_annotations,
                window,
                cx,
            );
            let suggestion_strip = self.render_suggestion_strip(cx);
            let marks = self.writing_marks(&input_entity, 0, window, cx);
            // Keep a short document's card or suggestion strip directly after its
            // last non-empty line, even when the note ends with a trailing newline.
            let content_height = (embedded_card.is_some() || suggestion_strip.is_some())
                .then(|| {
                    self.input.update(cx, |input, cx| {
                        let rope = input.text();
                        let trimmed = rope.to_string();
                        let trimmed_len = trimmed.trim_end_matches(['\r', '\n']).len();
                        let rows = rope.offset_to_point(trimmed_len).row + 1;
                        let last_u16 = rope.offset_to_offset_utf16(trimmed_len);
                        let first = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
                        let last = input.bounds_for_range(
                            last_u16..last_u16,
                            Bounds::default(),
                            window,
                            cx,
                        )?;
                        compute_content_height(trimmed_len, rows, first, last, note_layout_pending)
                    })
                })
                .flatten();
            let empty_note = self
                .state
                .note
                .as_ref()
                .is_some_and(|note| note.markdown.is_empty());
            let mut single = div()
                .id("writing-canvas")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                // Full-width borderless editor canvas
                .child(
                    div()
                        .id("markdown")
                        .relative()
                        .flex_1()
                        .when_some(content_height, |editor, h| editor.max_h(h))
                        .when(empty_note, |editor| editor.max_h(px(44.)))
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .capture_action(cx.listener(move |this, event: &Enter, window, cx| {
                            this.continue_list(&input_entity, 0, event, window, cx);
                        }))
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            let Some(links) = this.links.as_ref() else {
                                return;
                            };
                            match event.keystroke.key.as_str() {
                                "down" => {
                                    if !links.is_empty() {
                                        this.mention_selected =
                                            (this.mention_selected + 1) % links.len();
                                    }
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    cx.notify();
                                }
                                "up" => {
                                    if !links.is_empty() {
                                        this.mention_selected = if this.mention_selected == 0 {
                                            links.len() - 1
                                        } else {
                                            this.mention_selected - 1
                                        };
                                    }
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    cx.notify();
                                }
                                "enter" | "tab" => {
                                    if let Some(candidate) = links
                                        .get(this.mention_selected)
                                        .or_else(|| links.first())
                                        .cloned()
                                    {
                                        cx.stop_propagation();
                                        window.prevent_default();
                                        this.choose_link(candidate, window, cx);
                                    }
                                }
                                "escape" => {
                                    this.links = None;
                                    this.link_range = None;
                                    this.mention_selected = 0;
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    cx.notify();
                                }
                                _ => {}
                            }
                        }))
                        .on_key_up(
                            cx.listener(|this, _, window, cx| this.capture_selection(window, cx)),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                let mut changed = false;
                                if this.inspected_annotation.take().is_some() {
                                    changed = true;
                                }
                                if this.links.take().is_some() {
                                    this.link_range = None;
                                    this.mention_selected = 0;
                                    changed = true;
                                }
                                if changed {
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.capture_selection(window, cx)),
                        )
                        .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                            this.annotations_dirty = true;
                            cx.notify();
                        }))
                        .child(
                            Input::new(&self.input)
                                .appearance(false)
                                .h_full()
                                .px(px(EDITOR_PAD_X))
                                .py(px(EDITOR_PAD_Y)),
                        )
                        .child(marks)
                        .when(!positioned_annotations.is_empty(), |editor_wrap| {
                            let inspected_line = self.inspected_annotation;
                            editor_wrap.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .overflow_hidden()
                                    .children(positioned_annotations.into_iter().enumerate().map(
                                        |(idx, pill)| {
                                            let is_loading = pill.is_loading;
                                            let is_inspected =
                                                !is_loading && inspected_line == Some(pill.line);
                                            let line = pill.line;
                                            let (bg, fg, border) = if is_loading {
                                                (
                                                    theme::surface_subtle(),
                                                    theme::ink_muted(),
                                                    theme::border_subtle(),
                                                )
                                            } else if pill.is_error
                                                || pill.kind == InlineCalcKind::Notice
                                            {
                                                (
                                                    theme::tint_danger(),
                                                    theme::danger(),
                                                    theme::danger().opacity(0.28),
                                                )
                                            } else {
                                                (
                                                    theme::tint_warm(),
                                                    theme::claude_warm(),
                                                    theme::tint_warm_border(),
                                                )
                                            };
                                            div()
                                                .absolute()
                                                .left(pill.left)
                                                .top(pill.top)
                                                .h(pill.height)
                                                .flex()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .id(("ann-pill", idx))
                                                        .h(px(19.))
                                                        .flex()
                                                        .items_center()
                                                        .bg(bg)
                                                        .border_1()
                                                        .border_color(if is_inspected {
                                                            theme::claude_warm()
                                                        } else {
                                                            border
                                                        })
                                                        .when(is_loading, |s| s.font_normal())
                                                        .when(!is_loading, |s| {
                                                            s.cursor_pointer().font_medium().hover(
                                                                |s| {
                                                                    s.border_color(
                                                                        theme::claude_warm(),
                                                                    )
                                                                },
                                                            )
                                                        })
                                                        .rounded(px(theme::RADIUS_SM))
                                                        .px(px(6.))
                                                        .text_size(px(11.))
                                                        .line_height(px(11.))
                                                        .text_color(fg)
                                                        .whitespace_nowrap()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                if is_loading {
                                                                    return;
                                                                }
                                                                if this.inspected_annotation
                                                                    == Some(line)
                                                                {
                                                                    this.inspected_annotation =
                                                                        None;
                                                                } else {
                                                                    this.inspected_annotation =
                                                                        Some(line);
                                                                }
                                                                cx.notify();
                                                            }),
                                                        )
                                                        .child(pill.label),
                                                )
                                        },
                                    ))
                                    .when_some(
                                        inspected_popover,
                                        |overlay,
                                         (
                                            left,
                                            top,
                                            kind,
                                            source_row,
                                            expression,
                                            display,
                                            is_error,
                                            is_ai,
                                        )| {
                                            overlay.child(
                                                div()
                                                    .id("formula-inspector")
                                                    .absolute()
                                                    .left(left)
                                                    .top(top)
                                                    .max_w(px(360.))
                                                    .bg(theme::surface_elevated())
                                                    .border_1()
                                                    .border_color(theme::border_card())
                                                    .rounded(px(theme::RADIUS_LG))
                                                    .shadow(theme::shadow_popover())
                                                    .p_3()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1p5()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .gap_3()
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(theme::ink_muted())
                                                                    .child(
                                                                        annotation_inspector_title(
                                                                            kind, is_ai,
                                                                        ),
                                                                    ),
                                                            )
                                                            .child(Button::new("formula-source")
                                                                .label("Go to source")
                                                                .ghost().xsmall()
                                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                                    this.jump_to_note_row(source_row, window, cx);
                                                                })))
                                                            .child(
                                                                Button::new(
                                                                    "close-formula-inspector",
                                                                )
                                                                .label("Close")
                                                                .ghost()
                                                                .xsmall()
                                                                .compact()
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.inspected_annotation =
                                                                            None;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_medium()
                                                            .text_color(theme::ink())
                                                            .child(expression),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_semibold()
                                                            .text_color(
                                                                if is_error
                                                                    || kind
                                                                        == InlineCalcKind::Notice
                                                                {
                                                                    theme::danger()
                                                                } else {
                                                                    theme::claude_warm()
                                                                },
                                                            )
                                                            .child(display),
                                                    ),
                                            )
                                        },
                                    ),
                            )
                        })
                        // Floating inline @ mention picker popover
                        .when_some(diff_pills, |wrap, pills| wrap.child(pills))
                        .when_some(micro, |wrap, overlay| wrap.child(overlay))
                        .when_some(floating_card, |wrap, card| wrap.child(card))
                        .when_some(mention_popover, |editor_wrap, (left, top, rows)| {
                            editor_wrap.child(
                                div()
                                    .id("mention-popover")
                                    .absolute()
                                    .left(left)
                                    .top(top)
                                    .w(px(284.))
                                    .max_h(px(240.))
                                    .bg(theme::surface_elevated())
                                    .border_1()
                                    .border_color(theme::border_card())
                                    .rounded(px(theme::RADIUS_LG))
                                    .shadow(theme::shadow_popover())
                                    .p_1p5()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        div()
                                            .px_2()
                                            .py_1()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_medium()
                                                    .text_color(theme::ink_muted())
                                                    .child("Link note"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme::ink_subtle())
                                                    .child("Enter to select"),
                                            ),
                                    )
                                    .when(rows.is_empty(), |pop| {
                                        pop.child(
                                            div()
                                                .px_2()
                                                .py_2()
                                                .text_size(px(12.5))
                                                .text_color(theme::ink_muted())
                                                .child("No matching notes"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("mention-list")
                                            .overflow_y_scroll()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .children(rows.into_iter().map(
                                                |(idx, is_selected, candidate, folder)| {
                                                    let title = candidate.title.clone();
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "link-{}-{}",
                                                            idx, candidate.id.0
                                                        )))
                                                        .h(px(30.))
                                                        .px_2()
                                                        .rounded(px(theme::RADIUS_SM))
                                                        .cursor_pointer()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .when(is_selected, |row| {
                                                            row.bg(theme::sidebar_active())
                                                        })
                                                        .when(!is_selected, |row| {
                                                            row.hover(|s| {
                                                                s.bg(theme::sidebar_hover())
                                                            })
                                                        })
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(
                                                                move |this, _, window, cx| {
                                                                    cx.stop_propagation();
                                                                    this.choose_link(
                                                                        candidate.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ),
                                                        )
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .flex_1()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1p5()
                                                                .child(icons::icon_sized(
                                                                    icons::FILE_TEXT,
                                                                    13.0,
                                                                    theme::ink_muted(),
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .text_size(px(13.))
                                                                        .text_color(theme::ink())
                                                                        .whitespace_nowrap()
                                                                        .truncate()
                                                                        .child(title),
                                                                ),
                                                        )
                                                        .when_some(folder, |row, fname| {
                                                            row.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .max_w(px(90.))
                                                                    .text_size(px(11.))
                                                                    .text_color(theme::ink_subtle())
                                                                    .whitespace_nowrap()
                                                                    .truncate()
                                                                    .child(fname),
                                                            )
                                                        })
                                                },
                                            )),
                                    ),
                            )
                        }),
                );

            if empty_note {
                single = single.child(
                    div().absolute().top(px(40.)).left(px(EDITOR_PAD_X)).child(
                        Button::new("try-recipe-example")
                            .label("Try an interactive note")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.flush_editor(cx) {
                                    let result = this.state.create_recipe_example();
                                    report(&mut this.status, result, "");
                                    this.load_editor(window, cx);
                                    this.cancel_suggest_job();
                                }
                                cx.notify();
                            })),
                    ),
                );
            }
            if let Some(card) = embedded_card {
                single = single.child(card);
            } else if let Some(strip) = suggestion_strip {
                single = single.child(strip);
            }
            single
        };
        if let Some(code) = self.code_panel(cx) {
            canvas = canvas.child(
                div()
                    .id("code-strip")
                    .flex_shrink_0()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .w_full()
                    .px_5()
                    .py_2()
                    .child(code),
            );
        }

        if let Some(err_message) = status_banner {
            root = root.child(
                div()
                    .id("status-error-banner")
                    .mx_4()
                    .mb_1()
                    .px_3()
                    .py_1p5()
                    .rounded(px(theme::RADIUS_MD))
                    .bg(theme::tint_danger())
                    .border_1()
                    .border_color(theme::danger().opacity(0.3))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::danger())
                            .truncate()
                            .child(err_message),
                    )
                    .child(
                        Button::new("dismiss-status-error")
                            .label("Dismiss")
                            .ghost()
                            .xsmall()
                            .compact()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.status = "".into();
                                cx.notify();
                            })),
                    ),
            );
        }
        root = root.child(canvas);
        root
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context_menu = self.render_context_menu(cx);
        div()
            .relative()
            .size_full()
            .flex()
            .text_color(theme::ink())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.context_menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .when(self.sidebar, |root| root.child(self.sidebar(window, cx)))
            .capture_any_mouse_up(cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                if event.button == MouseButton::Left
                    && (this.live.has_pending_slider() || this.state.has_unflushed_controls())
                {
                    cx.defer_in(window, Self::finish_slider);
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.live.has_pending_slider() || this.state.has_unflushed_controls() {
                        cx.defer_in(window, Self::finish_slider);
                    }
                }),
            )
            .child(self.center(window, cx))
            .when(
                !self.show_settings && self.state.note.is_some() && self.views_panel,
                |root| root.child(self.derived(window, cx)),
            )
            .when_some(context_menu, |root, menu| root.child(menu))
    }
}

fn rotation_turn(value: f32) -> gpui::Percentage {
    percentage(value.rem_euclid(1.0))
}

fn ai_loader_emblem() -> impl IntoElement {
    div()
        .relative()
        .size(px(18.))
        .flex_shrink_0()
        // Outer orbital arc
        .child(
            div().absolute().inset_0().child(
                icons::icon_sized(
                    icons::AI_ORBIT_OUTER,
                    18.0,
                    theme::claude_warm().opacity(0.45),
                )
                .with_animation(
                    "ai-orbit-outer",
                    Animation::new(Duration::from_millis(2400)).repeat(),
                    |icon, delta| {
                        icon.with_transformation(Transformation::rotate(rotation_turn(delta)))
                    },
                ),
            ),
        )
        // Primary breathing star
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icons::icon_sized(icons::AI_BLOOM, 11.5, theme::claude_warm()).with_animation(
                        "ai-bloom-main-xf",
                        Animation::new(Duration::from_millis(2200)).repeat(),
                        |icon, delta| {
                            let breath = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                            let scale = 0.80 + 0.24 * breath;
                            icon.with_transformation(
                                Transformation::rotate(rotation_turn(delta * 0.5))
                                    .with_scaling(size(scale, scale)),
                            )
                        },
                    ),
                ),
        )
}

fn format_annotation_label(
    kind: InlineCalcKind,
    display: &str,
    ends_with_equals: bool,
    is_loading: bool,
) -> String {
    if is_loading {
        return "Updating…".to_owned();
    }
    match kind {
        InlineCalcKind::Equality => {
            if ends_with_equals {
                display.to_owned()
            } else {
                format!("= {display}")
            }
        }
        InlineCalcKind::Projection => {
            let clean = display
                .trim_start()
                .trim_start_matches(['=', '→'])
                .trim_start();
            format!("→ {clean}")
        }
        InlineCalcKind::Notice => display.to_owned(),
    }
}

fn annotation_inspector_title(kind: InlineCalcKind, is_ai: bool) -> &'static str {
    match (is_ai, kind) {
        (true, InlineCalcKind::Projection) => "AI projection",
        (true, InlineCalcKind::Notice) => "AI notice",
        (true, InlineCalcKind::Equality) => "AI inferred formula",
        (false, _) => "Inferred formula",
    }
}

fn has_real_suggestion_provider(config: &AiRoutingConfig) -> bool {
    match config.route(TaskCategory::Suggestion) {
        Some(ProviderConfig::Ollama { enabled, .. }) => *enabled,
        Some(ProviderConfig::CloudByok { .. } | ProviderConfig::DesktopCli { .. }) => true,
        None => false,
    }
}

fn job_source_matches(note: Option<&Note>, note_id: NoteId, markdown: &str) -> bool {
    note.is_some_and(|note| note.id == note_id && note.markdown == markdown)
}

fn proactive_suggest_eligible(
    config: &AiRoutingConfig,
    note: Option<&Note>,
    last_suggested: Option<&(NoteId, String)>,
) -> bool {
    if !has_real_suggestion_provider(config) {
        return false;
    }
    let Some(note) = note else {
        return false;
    };
    let trimmed = note.markdown.trim();
    if trimmed.chars().count() < 12 {
        return false;
    }
    !last_suggested.is_some_and(|(id, md)| *id == note.id && md == &note.markdown)
}

#[cfg(test)]
fn run_job(
    config: notes_domain::AiRoutingConfig,
    note: &notes_domain::Note,
    job: Job,
) -> std::result::Result<JobResult, AiError> {
    run_job_with_candidates(config, note, job, Vec::new(), HashMap::new())
}

fn run_job_with_candidates(
    config: notes_domain::AiRoutingConfig,
    note: &notes_domain::Note,
    job: Job,
    extra_candidates: Vec<(NoteId, String)>,
    candidate_texts: HashMap<NoteId, String>,
) -> std::result::Result<JobResult, AiError> {
    let compiler = compiler(config);
    match job {
        Job::Analyze(selection) => {
            let mut analysis = compiler.analyze_note_with_candidates(
                note,
                selection,
                &extra_candidates,
                &candidate_texts,
            )?;
            for suggestion in &mut analysis.suggestions {
                suggestion.view.drift_signature =
                    notes_eval::compute_drift_signature(&note.markdown);
            }
            Ok(JobResult::Analysis(analysis))
        }
        Job::Compile {
            intent,
            selection,
            candidates,
        } => match compiler.compile_view_spec_with_notes(
            note,
            &intent,
            selection.clone(),
            &candidates,
            &candidate_texts,
        )? {
            CompileOutcome::Compiled(mut view) => {
                view.drift_signature = notes_eval::compute_drift_signature(&note.markdown);
                Ok(JobResult::View(Box::new(view)))
            }
            CompileOutcome::NeedsDisambiguation {
                mention,
                candidates: options,
            } => Ok(JobResult::Choice(Box::new(Choice {
                intent,
                selection,
                candidates,
                mention,
                options,
            }))),
        },
        Job::Revise {
            view, instruction, ..
        } => {
            let mut next = match instruction {
                Some(instruction) => compiler.refine_view_spec(&view, note, &instruction)?,
                None => compiler.recompile_on_drift(&view, note)?,
            };
            next.drift_signature = notes_eval::compute_drift_signature(&note.markdown);
            Ok(JobResult::View(Box::new(next)))
        }
    }
}

fn hash_str(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn status_is_error(status: &SharedString) -> bool {
    let s = status.trim();
    if s.is_empty() {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    lower.starts_with("ai:")
        || lower.starts_with("could not")
        || lower.starts_with("cannot ")
        || lower.contains("error")
        || lower.contains("failed")
        || lower.contains("timed out")
        || lower.contains("invalid")
        || lower.contains("changed; no preview")
        || lower.contains("did not accept")
        || lower.contains("cannot be written")
}

fn compute_content_height(
    trimmed_len: usize,
    rows: usize,
    first: Bounds<Pixels>,
    last: Bounds<Pixels>,
    note_layout_pending: bool,
) -> Option<Pixels> {
    if note_layout_pending || trimmed_len == 0 || last.origin.x <= px(0.) {
        return None;
    }
    let line_h = last.size.height.max(first.size.height);
    let height = last.origin.y - first.origin.y + line_h;
    let min_expected = line_h * rows as f32 - px(1.);
    (line_h > px(0.) && height >= min_expected).then_some(height + px(2. * EDITOR_PAD_Y + 12.))
}

fn split_markdown_at_line(markdown: &str, anchor_line: usize) -> Option<(String, String, usize)> {
    let mut offset = 0usize;
    for (idx, raw) in markdown.split_inclusive('\n').enumerate() {
        offset += raw.len();
        if idx == anchor_line {
            let sep_len = if raw.ends_with("\r\n") {
                2
            } else if raw.ends_with('\n') {
                1
            } else {
                return None;
            };
            let top = markdown[..offset - sep_len].to_owned();
            let bottom = markdown[offset..].to_owned();
            if bottom.trim().is_empty() {
                return None;
            }
            return Some((top, bottom, sep_len));
        }
    }
    None
}

fn position_annotations_in_input(
    target_input: &InputEntity,
    rows: &[&CachedAnnotation],
    byte_offset: usize,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<PositionedAnnotation> {
    if rows.is_empty() {
        return Vec::new();
    }
    target_input.update(cx, |input, cx| {
        let Some(origin) = input.bounds_for_range(0..0, Bounds::default(), window, cx) else {
            return Vec::new();
        };
        let visible_top = origin.origin.y;
        let targets: Vec<(&CachedAnnotation, usize)> = {
            let rope = input.text();
            rows.iter()
                .filter_map(|cached| {
                    let local_byte = cached.row.anchor_byte.checked_sub(byte_offset)?;
                    Some((*cached, rope.offset_to_offset_utf16(local_byte)))
                })
                .collect()
        };
        targets
            .into_iter()
            .filter_map(|(CachedAnnotation { row, label, .. }, utf16)| {
                let bounds = input.bounds_for_range(utf16..utf16, Bounds::default(), window, cx)?;
                if bounds.origin.x <= px(0.) {
                    return None;
                }
                let top = px(EDITOR_PAD_Y) + (bounds.origin.y - visible_top);
                let left = px(EDITOR_PAD_X) + bounds.origin.x + px(ANNOTATION_GAP_X);
                Some(PositionedAnnotation {
                    line: row.line,
                    left,
                    top,
                    height: bounds.size.height,
                    kind: row.kind,
                    label: label.clone(),
                    expression: row.expression.clone(),
                    display: row.display.clone(),
                    is_error: row.is_error,
                    is_ai: row.is_ai,
                    is_loading: row.is_loading,
                })
            })
            .collect()
    })
}

fn render_split_annotation_pills(
    pills: Vec<PositionedAnnotation>,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .children(pills.into_iter().enumerate().map(|(idx, pill)| {
            let (bg, fg, border) = if pill.is_loading {
                (
                    theme::surface_subtle(),
                    theme::ink_muted(),
                    theme::border_subtle(),
                )
            } else if pill.is_error || pill.kind == InlineCalcKind::Notice {
                (
                    theme::tint_danger(),
                    theme::danger(),
                    theme::danger().opacity(0.28),
                )
            } else {
                (
                    theme::tint_warm(),
                    theme::claude_warm(),
                    theme::tint_warm_border(),
                )
            };
            let row = pill.line;
            div()
                .id(("split-ann-pill", idx))
                .when(!pill.is_loading, |pill| {
                    pill.cursor_pointer()
                        .tooltip(move |window, cx| Tooltip::new("Go to source").build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump_to_note_row(row, window, cx)
                        }))
                })
                .absolute()
                .left(pill.left)
                .top(pill.top)
                .h(pill.height)
                .flex()
                .items_center()
                .child(
                    div()
                        .h(px(19.))
                        .flex()
                        .items_center()
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .rounded(px(theme::RADIUS_SM))
                        .px(px(6.))
                        .text_size(px(11.))
                        .line_height(px(11.))
                        .font_medium()
                        .text_color(fg)
                        .whitespace_nowrap()
                        .child(pill.label),
                )
        }))
}

fn utf8_to_utf16_offset(text: &str, byte_offset: usize) -> usize {
    text.get(..byte_offset)
        .map_or(0, |prefix| prefix.encode_utf16().count())
}

fn cache_annotation_offsets(text: &str, rows: Vec<AnnotationRow>) -> Vec<CachedAnnotation> {
    // Merged rows are ordered by line, so each source byte is visited at most once.
    let mut previous_byte = 0;
    let mut utf16 = 0;
    rows.into_iter()
        .filter_map(|row| {
            utf16 += text
                .get(previous_byte..row.anchor_byte)?
                .encode_utf16()
                .count();
            previous_byte = row.anchor_byte;
            let label = format_annotation_label(
                row.kind,
                &row.display,
                row.ends_with_equals,
                row.is_loading,
            );
            Some(CachedAnnotation { row, utf16, label })
        })
        .collect()
}

fn utf16_range(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    if range.is_empty() {
        return None;
    }
    let offset = |target| {
        let mut count = 0;
        for (byte, ch) in text.char_indices() {
            if count == target {
                return Some(byte);
            }
            count += ch.len_utf16();
        }
        (count == target).then_some(text.len())
    };
    Some(offset(range.start)?..offset(range.end)?)
}

fn mention_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let prefix = text.get(..cursor)?;
    let start = prefix
        .rfind(|ch: char| ch.is_whitespace() || ch == '(' || ch == '[')
        .map_or(0, |offset| {
            offset + prefix[offset..].chars().next().unwrap().len_utf8()
        });
    prefix[start..].starts_with('@').then_some(start..cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::annotations;
    use crate::app_state::merged_annotations;

    #[test]
    fn picker_only_accepts_at_token_at_cursor() {
        assert_eq!(mention_at("é @Fin next", 7), Some(3..7));
        assert_eq!(mention_at("see (@Plan", 10), Some(5..10));
        assert_eq!(mention_at("[@", 2), Some(1..2));
        assert_eq!(mention_at("user@host", 9), None);
    }

    #[test]
    fn offline_ambiguity_can_be_resolved_to_one_id() {
        use notes_storage::{NoteStore, SqliteNoteStore};
        let mut store = SqliteNoteStore::open(":memory:").unwrap();
        let note = store.create_note("Plan", "Review Budget").unwrap();
        let first = store.create_note("Budget", "First").unwrap().id;
        let second = store.create_note("Budget", "Second").unwrap().id;
        let job = |ids: &[NoteId]| Job::Compile {
            intent: "Show Budget as a table".into(),
            selection: None,
            candidates: ids.iter().map(|&id| (id, "Budget".into())).collect(),
        };
        let JobResult::Choice(choice) =
            run_job(Default::default(), &note, job(&[first, second])).unwrap()
        else {
            panic!()
        };
        assert_eq!(choice.options.len(), 2);
        let JobResult::View(view) = run_job(Default::default(), &note, job(&[second])).unwrap()
        else {
            panic!()
        };
        assert_eq!(view.referenced_notes, vec![second]);
    }

    #[test]
    fn selection_converts_native_utf16_offsets_to_utf8() {
        assert_eq!(utf16_range("💡text", 2..6), Some(4..8));
        assert_eq!(utf16_range("💡text", 1..2), None);
        assert_eq!(utf8_to_utf16_offset("💡text", 4), 2);
        assert_eq!(utf8_to_utf16_offset("💡text", 8), 6);
    }

    #[test]
    fn annotation_offsets_match_each_anchor_after_unicode_and_crlf() {
        let note = "💡 Budget\r\n2 + 2 =\r\n🌎 Trip\r\n9 / 3 =";
        let rows = cache_annotation_offsets(note, annotations(note));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].row.display, "4");
        assert_eq!(rows[1].row.display, "3");
        for row in rows {
            assert_eq!(row.utf16, utf8_to_utf16_offset(note, row.row.anchor_byte));
        }
    }

    #[test]
    fn inline_annotations_anchor_at_end_of_each_calculation_line() {
        let note = "2+2+3+4+43213123\ndsdsa\n3213+32123123\n2 + 2 =  ";
        let rows = annotations(note);
        assert_eq!(rows.len(), 3);
        assert_eq!(&note[..rows[0].anchor_byte], "2+2+3+4+43213123");
        assert_eq!(rows[0].display, "43213134");
        assert!(!rows[0].ends_with_equals);
        assert_eq!(
            &note[..rows[1].anchor_byte],
            "2+2+3+4+43213123\ndsdsa\n3213+32123123"
        );
        assert_eq!(rows[1].display, "32126336");
        assert!(!rows[1].ends_with_equals);
        assert_eq!(
            &note[..rows[2].anchor_byte],
            "2+2+3+4+43213123\ndsdsa\n3213+32123123\n2 + 2 ="
        );
        assert_eq!(rows[2].display, "4");
        assert!(rows[2].ends_with_equals);
    }

    #[test]
    fn prose_total_line_annotation_suppresses_equals_prefix_and_keeps_formula() {
        let note = "Compré 3 productos de $45.000 cada uno, con un descuento del 15% y envío de $8.000.\n\nTotal a pagar: [ ]";
        let rows = annotations(note);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line, 2);
        assert_eq!(&note[..rows[0].anchor_byte], note);
        assert_eq!(rows[0].display, "$122.750");
        assert_eq!(rows[0].expression, "3 × $45.000 × (1 - 15%) + $8.000");
        assert!(rows[0].ends_with_equals);
    }

    #[test]
    fn proactive_suggest_eligibility_checks_provider_length_and_dedup() {
        use notes_domain::{CloudProviderKind, DesktopCli, SyncMeta};
        let make_note = |id: u128, markdown: &str| Note {
            id: NoteId::from_u128(id),
            title: "Test".into(),
            markdown: markdown.into(),
            document: None,
            folder_id: None,
            parent_note_id: None,
            sync: SyncMeta {
                revision: 1,
                created_at_ms: 0,
                modified_at_ms: 0,
                deleted: false,
            },
        };
        let rich = make_note(1, "Monthly rent $1200, utilities $150");
        let short = make_note(1, "Hi there");
        let empty = make_note(1, "   \n\t  ");

        assert!(job_source_matches(Some(&rich), rich.id, &rich.markdown,));
        assert!(!job_source_matches(
            Some(&rich),
            rich.id,
            "Monthly rent $1300, utilities $150",
        ));

        // Unconfigured fallback -> skipped.
        let fallback = AiRoutingConfig::default();
        assert!(!proactive_suggest_eligible(&fallback, Some(&rich), None));

        // Disabled Ollama -> skipped.
        let ollama_off = AiRoutingConfig {
            default_provider: Some(ProviderConfig::Ollama {
                endpoint: "http://localhost:11434".into(),
                model: "qwen3:8b".into(),
                enabled: false,
            }),
            ..Default::default()
        };
        assert!(!proactive_suggest_eligible(&ollama_off, Some(&rich), None));

        // Enabled Ollama -> eligible.
        let ollama_on = AiRoutingConfig {
            default_provider: Some(ProviderConfig::Ollama {
                endpoint: "http://localhost:11434".into(),
                model: "qwen3:8b".into(),
                enabled: true,
            }),
            ..Default::default()
        };
        assert!(proactive_suggest_eligible(&ollama_on, Some(&rich), None));

        // Configured CLI provider -> eligible for rich note, skipped for empty/short/None/duplicate.
        let cli_cfg = AiRoutingConfig {
            default_provider: Some(ProviderConfig::DesktopCli {
                cli: DesktopCli::Codex,
                model: None,
                extra_args: vec![],
            }),
            ..Default::default()
        };
        assert!(proactive_suggest_eligible(&cli_cfg, Some(&rich), None));
        assert!(!proactive_suggest_eligible(&cli_cfg, None, None));
        assert!(!proactive_suggest_eligible(&cli_cfg, Some(&empty), None));
        assert!(!proactive_suggest_eligible(&cli_cfg, Some(&short), None));

        // Duplicate (note_id, markdown) -> skipped; edited markdown or different note -> eligible.
        let last = (rich.id, rich.markdown.clone());
        assert!(!proactive_suggest_eligible(
            &cli_cfg,
            Some(&rich),
            Some(&last)
        ));
        let edited = make_note(1, "Monthly rent $1250, utilities $150");
        assert!(proactive_suggest_eligible(
            &cli_cfg,
            Some(&edited),
            Some(&last)
        ));
        let other = make_note(2, &rich.markdown);
        assert!(proactive_suggest_eligible(
            &cli_cfg,
            Some(&other),
            Some(&last)
        ));

        // Task-specific CloudByok override for Suggestion -> eligible even without default_provider.
        let mut routed = AiRoutingConfig::default();
        routed.routes.insert(
            TaskCategory::Suggestion,
            ProviderConfig::CloudByok {
                kind: CloudProviderKind::OpenAi,
                endpoint: "https://api.openai.com/v1".into(),
                model: "o4-mini".into(),
                api_key_env: "OPENAI_API_KEY".into(),
                inline_api_key: None,
            },
        );
        assert!(proactive_suggest_eligible(&routed, Some(&rich), None));
    }

    #[test]
    fn merged_annotations_prefers_deterministic_and_fills_uncovered_lines_with_ai() {
        let note = "2 + 2 =\nHow much is 30 USD in COP?  \nSplit 180 between 3 people:";
        let ai_calcs = vec![
            CompiledInlineCalc {
                line: 0,
                kind: InlineCalcKind::Equality,
                formula: "AI guess for line 0".into(),
                display: "5".into(),
                value: Some(5.0),
                extraction_rules: vec![],
                expr: None,
            },
            CompiledInlineCalc {
                line: 1,
                kind: InlineCalcKind::Equality,
                formula: "30 USD × 4000 COP/USD".into(),
                display: "$120.000 COP".into(),
                value: Some(120000.0),
                extraction_rules: vec![],
                expr: None,
            },
            CompiledInlineCalc {
                line: 2,
                kind: InlineCalcKind::Equality,
                formula: "180 / 3".into(),
                display: "60".into(),
                value: Some(60.0),
                extraction_rules: vec![],
                expr: None,
            },
        ];

        let snapshots = capture_line_snapshots(note, &ai_calcs);
        let rows = merged_annotations(note, &ai_calcs, &snapshots, false);
        assert_eq!(rows.len(), 3);

        // Line 0: deterministic wins.
        assert_eq!(rows[0].line, 0);
        assert_eq!(rows[0].display, "4");
        assert!(!rows[0].is_ai);

        // Line 1: AI fills uncovered line, anchored to trimmed end of line.
        assert_eq!(rows[1].line, 1);
        assert_eq!(rows[1].display, "$120.000 COP");
        assert_eq!(rows[1].expression, "30 USD × 4000 COP/USD");
        assert!(rows[1].is_ai);
        assert!(rows[1].ends_with_equals);
        assert_eq!(
            &note[..rows[1].anchor_byte],
            "2 + 2 =\nHow much is 30 USD in COP?"
        );

        // Line 2: AI fills uncovered line.
        assert_eq!(rows[2].line, 2);
        assert_eq!(rows[2].display, "60");
        assert!(rows[2].is_ai);
        assert!(rows[2].ends_with_equals);
    }

    #[test]
    fn ai_inline_calc_with_expr_re_evaluates_locally_on_note_edits() {
        use notes_domain::{Expr, ExtractionRule};

        let ai_calcs = vec![CompiledInlineCalc {
            line: 2,
            kind: InlineCalcKind::Equality,
            formula: "Sum of all items".into(),
            display: "$70 USD".into(),
            value: Some(70.0),
            extraction_rules: vec![ExtractionRule::KeyValueNumbers {
                pattern: String::new(),
                output_var: "items".into(),
            }],
            expr: Some(Expr::Sum(Box::new(Expr::Var("items".into())))),
        }];

        let initial = "Coffee: 30\nTaxi: 40\nTrip subtotal:";
        let snapshots = capture_line_snapshots(initial, &ai_calcs);
        let rows_initial = merged_annotations(initial, &ai_calcs, &snapshots, false);
        assert_eq!(rows_initial.len(), 1);
        assert_eq!(rows_initial[0].line, 2);
        assert_eq!(rows_initial[0].display, "$70 USD");
        assert!(rows_initial[0].is_ai);
        assert!(!rows_initial[0].is_loading);

        let edited = "Coffee: 50\nTaxi: 65\nTrip subtotal:";
        let rows_edited = merged_annotations(edited, &ai_calcs, &snapshots, true);
        assert_eq!(rows_edited.len(), 1);
        assert_eq!(rows_edited[0].line, 2);
        assert_eq!(rows_edited[0].display, "$115 USD");
        assert!(rows_edited[0].is_ai);
        assert!(!rows_edited[0].is_loading);
    }

    #[test]
    fn stale_ai_inline_calc_without_extraction_rules_shows_loading_or_hides() {
        let ai_calcs = vec![CompiledInlineCalc {
            line: 0,
            kind: InlineCalcKind::Equality,
            formula: "4 × 3000".into(),
            display: "12.000".into(),
            value: Some(12000.0),
            extraction_rules: vec![],
            expr: None,
        }];

        let initial = "Si la calculadora muestra 4 peras a 3000, el total seria";
        let snapshots = capture_line_snapshots(initial, &ai_calcs);

        // Unchanged line shows the cached AI result.
        let rows_initial = merged_annotations(initial, &ai_calcs, &snapshots, false);
        assert_eq!(rows_initial.len(), 1);
        assert_eq!(rows_initial[0].display, "12.000");
        assert!(rows_initial[0].is_ai);
        assert!(!rows_initial[0].is_loading);

        // Edited line while AI is pending shows live loading state instead of stale result.
        let edited = "Si la calculadora muestra 6 peras a 3000, el total seria";
        let rows_loading = merged_annotations(edited, &ai_calcs, &snapshots, true);
        assert_eq!(rows_loading.len(), 1);
        assert_eq!(rows_loading[0].line, 0);
        assert_eq!(rows_loading[0].display, "Updating…");
        assert!(rows_loading[0].is_ai);
        assert!(rows_loading[0].is_loading);

        // Edited line when AI is not pending hides the stale result.
        let rows_hidden = merged_annotations(edited, &ai_calcs, &snapshots, false);
        assert!(rows_hidden.is_empty());
    }

    #[test]
    fn inline_pill_label_formats_equality_projection_and_notice_kinds() {
        assert_eq!(
            format_annotation_label(InlineCalcKind::Equality, "12.000", false, false),
            "= 12.000"
        );
        assert_eq!(
            format_annotation_label(InlineCalcKind::Equality, "12.000", true, false),
            "12.000"
        );
        assert_eq!(
            format_annotation_label(InlineCalcKind::Projection, "500 g", false, false),
            "→ 500 g"
        );
        assert_eq!(
            format_annotation_label(InlineCalcKind::Projection, "→ 500 g", false, false),
            "→ 500 g"
        );
        assert_eq!(
            format_annotation_label(InlineCalcKind::Projection, "= 500 g", true, false),
            "→ 500 g"
        );
        assert_eq!(
            format_annotation_label(
                InlineCalcKind::Notice,
                "×2.5 para 10 personas",
                false,
                false
            ),
            "×2.5 para 10 personas"
        );
        assert_eq!(
            format_annotation_label(InlineCalcKind::Projection, "500 g", false, true),
            "Updating…"
        );

        assert_eq!(
            annotation_inspector_title(InlineCalcKind::Projection, true),
            "AI projection"
        );
        assert_eq!(
            annotation_inspector_title(InlineCalcKind::Notice, true),
            "AI notice"
        );
        assert_eq!(
            annotation_inspector_title(InlineCalcKind::Equality, true),
            "AI inferred formula"
        );
        assert_eq!(
            annotation_inspector_title(InlineCalcKind::Equality, false),
            "Inferred formula"
        );
    }

    #[test]
    fn cached_proactive_analysis_persists_across_reopen_and_skips_re_invoking_ai() {
        use notes_domain::{DesktopCli, Expr, ExtractionRule, ViewPrimitive, ViewSpecId};
        use notes_storage::SqliteNoteStore;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dendrite-desktop-ai-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("dendrite.sqlite3");

        let cli_cfg = AiRoutingConfig {
            default_provider: Some(ProviderConfig::DesktopCli {
                cli: DesktopCli::Codex,
                model: None,
                extra_args: vec![],
            }),
            ..Default::default()
        };
        let markdown = "Coffee: 30\nTaxi: 40\nTrip subtotal:";

        let note_id;
        let analysis;
        {
            let store = SqliteNoteStore::open(&db_path).unwrap();
            let mut desktop = Desktop::new(store).unwrap();
            desktop.save_settings(cli_cfg.clone()).unwrap();
            desktop.create().unwrap();
            desktop.edit(markdown.into()).unwrap();
            let note = desktop.note.as_ref().unwrap();
            note_id = note.id;

            // Before caching, proactive suggest would invoke AI.
            assert!(proactive_suggest_eligible(
                &desktop.settings,
                desktop.note.as_ref(),
                None
            ));

            analysis = ProactiveAnalysis {
                inline_calcs: vec![CompiledInlineCalc {
                    line: 2,
                    kind: InlineCalcKind::Equality,
                    formula: "Sum of items".into(),
                    display: "$70 USD".into(),
                    value: Some(70.0),
                    extraction_rules: vec![ExtractionRule::KeyValueNumbers {
                        pattern: String::new(),
                        output_var: "items".into(),
                    }],
                    expr: Some(Expr::Sum(Box::new(Expr::Var("items".into())))),
                }],
                suggestions: vec![Suggestion {
                    id: "trip-summary".into(),
                    label: "Trip Summary".into(),
                    description: "Expense breakdown".into(),
                    source_selection: None,
                    view: ViewSpec {
                        id: ViewSpecId::from_u128(42),
                        source_note: note_id,
                        label: "Trip Summary".into(),
                        pinned: false,
                        referenced_notes: vec![],
                        extraction_rules: vec![],
                        drift_signature: String::new(),
                        anchor_line: None,
                        anchor_block: None,
                        controls_state: Default::default(),
                        primitive: ViewPrimitive::Metric {
                            label: "Total".into(),
                            value: Expr::Number(70.0),
                            unit: Some("USD".into()),
                        },
                    },
                }],
            };
            desktop.save_ai_cache(note_id, markdown, &analysis).unwrap();
        }

        // Reopen Desktop on the same SQLite database.
        let store = SqliteNoteStore::open(&db_path).unwrap();
        let desktop = Desktop::new(store).unwrap();
        let reopened_note = desktop.note.as_ref().unwrap();
        assert_eq!(reopened_note.id, note_id);
        assert_eq!(reopened_note.markdown, markdown);

        let cached = desktop
            .load_ai_cache(reopened_note.id, &reopened_note.markdown)
            .unwrap()
            .expect("cached ProactiveAnalysis must survive reopening Desktop");
        assert_eq!(cached, analysis);

        // Restoring last_suggested from the cache prevents re-invoking AI on reopen.
        let last_suggested = Some((reopened_note.id, reopened_note.markdown.clone()));
        assert!(!proactive_suggest_eligible(
            &desktop.settings,
            desktop.note.as_ref(),
            last_suggested.as_ref()
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_markdown_at_line_splits_mid_doc_and_skips_trailing_newline() {
        let md = "Intro\n- Arriendo: $820.000\n\n¿Cuánto duro?\n";
        let (top, bottom, sep_len) = split_markdown_at_line(md, 1).unwrap();
        assert_eq!(top, "Intro\n- Arriendo: $820.000");
        assert_eq!(bottom, "\n¿Cuánto duro?\n");
        assert_eq!(sep_len, 1);

        assert!(split_markdown_at_line("Line 0\nLine 1\n", 1).is_none());
        assert!(split_markdown_at_line("Line 0\nLine 1", 1).is_none());
    }

    #[test]
    fn status_is_error_flags_failures_and_ignores_routine_messages() {
        assert!(status_is_error(&"AI: timed out".into()));
        assert!(status_is_error(&"Could not generate the view: boom".into()));
        assert!(status_is_error(
            &"This value cannot be written to the note".into()
        ));
        assert!(!status_is_error(&"".into()));
        assert!(!status_is_error(&"Saved locally".into()));
        assert!(!status_is_error(&"Unsaved…".into()));
    }

    #[test]
    fn content_height_never_clamps_unlaid_out_or_stale_multiline_notes() {
        let line_h = px(22.);
        let first = Bounds::new(point(px(0.), px(0.)), size(px(0.), line_h));
        let laid_out_8_rows = Bounds::new(point(px(140.), px(22. * 7.)), size(px(0.), line_h));
        let stale_1_row = Bounds::new(point(px(120.), px(0.)), size(px(0.), line_h));
        let fallback_origin = Bounds::new(point(px(0.), px(0.)), size(px(0.), line_h));

        // Never clamp while initial note layout is still pending.
        assert_eq!(
            compute_content_height(100, 8, first, laid_out_8_rows, true),
            None
        );
        // Never clamp empty notes.
        assert_eq!(
            compute_content_height(0, 1, first, laid_out_8_rows, false),
            None
        );
        // Reject fallback (0, 0) bounds and stale 1-row bounds for an 8-row note.
        assert_eq!(
            compute_content_height(100, 8, first, fallback_origin, false),
            None
        );
        assert_eq!(
            compute_content_height(100, 8, first, stale_1_row, false),
            None
        );
        // Accept full 8-row bounds (including notes with a trailing newline trimmed by caller).
        let expected = line_h * 8. + px(2. * EDITOR_PAD_Y + 12.);
        assert_eq!(
            compute_content_height(100, 8, first, laid_out_8_rows, false),
            Some(expected)
        );
    }
}
