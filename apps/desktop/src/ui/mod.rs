mod actions;
mod ai_gate;
mod block_editor;
mod breadcrumbs;
mod commands;
mod context;
mod context_menu;
mod context_view;
mod derived;
#[cfg(test)]
mod editor_tests;
mod error_text;
pub mod icons;
mod image_block;
mod image_text;
mod inline;
mod lens_origin;
mod live;
mod navigation;
mod number_format;
mod palette;
mod provider_picker;
mod settings;
mod sidebar;
mod status;
pub mod theme;
mod trash;
mod ui_state;
mod writing;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    time::Duration,
};

use gpui::{
    Animation, AnimationExt as _, App, AppContext, Context, Entity, EntityInputHandler,
    KeyDownEvent, MouseButton, SharedString, Subscription, Task, Transformation, Window,
    WindowControlArea, div, percentage, point, prelude::*, px, size,
};
use gpui_component::{
    InteractiveElementExt as _, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    tooltip::Tooltip,
};
use notes_ai::{AiError, CompileOutcome};
use notes_domain::{
    AiRoutingConfig, CompiledInlineCalc, FolderId, InlineCalcKind, Note, NoteId, ProactiveAnalysis,
    ProviderConfig, Suggestion, TaskCategory, ViewSpec, ViewSpecId,
};
use notes_i18n::t;
use notes_storage::NoteCandidate;
use theme::SingleLine as _;

use crate::app_state::{
    AnnotationRow, Desktop, InlineCalcSnapshot, Result, block_annotations, cancellable_compiler,
    capture_line_snapshots, compiler,
};
use context_menu::{ContextMenuState, ContextMenuTarget};
use sidebar::FolderDraftMode;

type InputEntity = Entity<InputState>;

const EDITOR_PAD_X: f32 = 26.0;
const EDITOR_PAD_Y: f32 = 8.0;
const ANALYSIS_HISTORY_LIMIT: usize = 8;

struct CachedAnnotation {
    row: AnnotationRow,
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
    /// Origin marks of the strip's lenses per block, rebuilt with the row plans.
    lens_marks: Vec<Vec<lens_origin::LensMark>>,
    /// The lens whose origin is highlighted, from hovering its chip or a block's tag.
    hovered_lens: Option<String>,
    /// The origin block under the pointer, which shows its lens tag.
    hovered_lens_row: Option<usize>,
    /// The pointer is over that block's tag, which sits above the block, outside its row.
    lens_tag_hovered: bool,
    /// The pointer is over the Live lenses strip: every origin shows its rail.
    lens_strip_hovered: bool,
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
    inspecting: bool,
    show_settings: bool,
    annotations_dirty: bool,
    note_layout_pending: bool,
    inspected_annotation: Option<usize>,
    status: status::Status,
    code_output: HashMap<usize, (bool, SharedString)>,
    dirty_save: bool,
    save_job: Option<Task<()>>,
    job: Option<Task<()>>,
    busy: bool,
    suggest_job: Option<Task<()>>,
    suggest_busy: bool,
    last_suggested: Option<(NoteId, String)>,
    /// Markdown the in-flight proactive job was scheduled for.
    suggest_source: Option<(NoteId, String)>,
    /// Fingerprint of the context sidecar (tool facts) the installed analysis saw, so it is
    /// redone when gh/curl facts arrive or change. `None` = unknown (e.g. loaded from cache).
    analysis_context: Option<(NoteId, u64)>,
    /// Markdown the last Derived View drift revision was scheduled for.
    drift_source: Option<(NoteId, String)>,
    palette: Option<palette::PaletteState>,
    palette_input: InputEntity,
    nav: navigation::NavHistory,
    trash_open: bool,
    /// Sidebar model picker and the provider setup guide.
    picker: provider_picker::PickerState,
    /// Local-tool context engine: entities, facts, claims, tool badges and the bell.
    context: context::ContextState,
    /// Text recognized in the open note's images (AI context).
    image_text: image_text::ImageTextState,
    /// Horizontal padding of the writing surface, derived from the available width.
    content_pad_x: f32,
    /// Focus target for the editor itself (block-selection mode, no note open).
    focus_handle: gpui::FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Installs app-wide key bindings, menus and lifecycle hooks.
pub fn init(cx: &mut App) {
    actions::bind(cx);
    cx.set_menus(actions::menus());
    cx.on_window_closed(|cx| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

fn field(placeholder: String, window: &mut Window, cx: &mut Context<Editor>) -> InputEntity {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

/// Records `result` in the status line: errors stay until dismissed, successes only replace
/// the status when `success` is non-empty (routine saves are silent, like Notion).
fn report<T>(
    status: &mut status::Status,
    result: Result<T>,
    success: impl Into<String>,
) -> Option<T> {
    match result {
        Ok(value) => {
            let success: String = success.into();
            if !success.is_empty() {
                status.set_info(success);
            }
            Some(value)
        }
        Err(error) => {
            status.set_error(error_text::localize(&*error));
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
                .placeholder(t!("app.placeholder.editor"))
        });
        let search = field(t!("app.placeholder.search"), window, cx);
        let folder_input = field(t!("app.placeholder.folder_name"), window, cx);
        let ask = field(t!("app.placeholder.ask_view"), window, cx);
        let refine = field(t!("app.placeholder.refine_view"), window, cx);
        let inspector = cx.new(|cx| InputState::new(window, cx).multi_line(true).rows(12));
        let settings = settings::Settings::new(window, cx);
        let palette_input = field(t!("app.placeholder.palette"), window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &palette_input,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.confirm_palette(None, window, cx),
                    InputEvent::Change => {
                        if let Some(palette) = this.palette.as_mut() {
                            palette.selected = 0;
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            ),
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
                .update(cx, |editor, cx| {
                    editor.persist_ui_state();
                    editor.flush_editor(cx)
                })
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
            lens_marks: Vec::new(),
            hovered_lens: None,
            hovered_lens_row: None,
            lens_tag_hovered: false,
            lens_strip_hovered: false,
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
            inspecting: false,
            show_settings: false,
            annotations_dirty: true,
            note_layout_pending: true,
            inspected_annotation: None,
            status: status::Status::default(),
            code_output: HashMap::new(),
            dirty_save: false,
            save_job: None,
            job: None,
            busy: false,
            suggest_job: None,
            suggest_busy: false,
            last_suggested: None,
            suggest_source: None,
            analysis_context: None,
            drift_source: None,
            palette: None,
            palette_input,
            nav: navigation::NavHistory::default(),
            trash_open: false,
            picker: Default::default(),
            context: Default::default(),
            image_text: Default::default(),
            content_pad_x: EDITOR_PAD_X,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        editor.restore_ui_state();
        // The saved language may differ from the system one the menus were built with.
        cx.set_menus(actions::menus());
        theme::apply(window, cx);
        editor
            ._subscriptions
            .push(cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(window, cx);
                window.refresh();
                cx.notify();
            }));
        editor
            ._subscriptions
            .push(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.on_window_activated(window, cx);
                }
            }));
        editor.init_context(window, cx);
        // Finds installed AI providers; with nothing configured yet it picks one.
        editor.detect_installed_clis(false, window, cx);
        editor.reveal_active_ancestors();
        editor.load_editor(window, cx);
        editor.focus_note_start(window, cx);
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
        self.doc_cache = None;
        self.views_panel = matches!(self.effective_lens_mode(), Some(inline::LensMode::Drawer));
        self.annotations_dirty = true;
    }

    fn load_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_live_changes();
        self.lens_mode = None;
        self.last_open_lens = inline::LensMode::Embedded;
        self.doc_cache = None;
        self.cancel_save_job();
        self.dirty_save = false;
        self.cancel_job();
        self.cancel_suggest_job();
        self.code_output.clear();
        self.selection = None;
        self.ai_suggestions.clear();
        self.ai_inline_calcs.clear();
        self.ai_calc_snapshots = InlineCalcSnapshot::default();
        self.analysis_history.clear();
        self.annotation_cache = None;
        self.last_suggested = None;
        self.drift_source = None;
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
        self.analysis_context = None;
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
        self.schedule_image_text(window, cx);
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
        self.suggest_source = None;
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

    /// When the current note only differs cosmetically from the last analyzed
    /// markdown, moves the installed analysis onto the current text and returns
    /// `true` so no new AI run is needed.
    fn rebase_analysis_onto_current(&mut self) -> bool {
        let Some(note) = self.state.note.as_ref() else {
            return false;
        };
        let Some((id, analyzed)) = self.last_suggested.as_ref() else {
            return false;
        };
        if *id != note.id {
            return false;
        }
        if *analyzed == note.markdown {
            return true;
        }
        let current = ProactiveAnalysis {
            inline_calcs: self.ai_inline_calcs.clone(),
            suggestions: self.ai_suggestions.clone(),
        };
        let Some(rebased) = ai_gate::rebase_analysis(analyzed, &note.markdown, &current) else {
            return false;
        };
        let (note_id, markdown) = (note.id, note.markdown.clone());
        self.install_analysis(&markdown, rebased);
        self.last_suggested = Some((note_id, markdown));
        true
    }

    pub(super) fn schedule_proactive_suggest(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Cosmetic edits (whitespace, empty blocks, bare markers, focus
        // normalization) keep the previous analysis, re-anchored in place.
        if self.rebase_analysis_onto_current() {
            return;
        }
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
        // A job for equivalent content is already queued or running: let it finish.
        if self.suggest_job.is_some()
            && self.suggest_source.as_ref().is_some_and(|(id, md)| {
                *id == note.id && !ai_gate::is_meaningful_change(md, &note.markdown)
            })
        {
            return;
        }
        self.cancel_suggest_job();
        let note_id = note.id;
        let note_markdown = note.markdown.clone();
        self.suggest_source = Some((note_id, note_markdown.clone()));
        let settings = self.state.settings.clone();
        let executor = cx.background_executor().clone();
        self.suggest_job = Some(cx.spawn_in(window, async move |this, cx| {
            // Dropping this task (a newer edit, another note, Cancel) kills the CLI run.
            let cancel = notes_ai::CancelToken::default();
            let _cancel_on_drop = cancel.cancel_on_drop();
            let debounce_ms = if settings.fast_mode { 1200 } else { 2000 };
            executor.timer(Duration::from_millis(debounce_ms)).await;
            let still_current = this
                .update_in(cx, |editor, _, cx| {
                    let matches = editor.state.settings == settings
                        && job_content_matches(editor.state.note.as_ref(), note_id, &note_markdown)
                        // Tool facts for this note are on their way: analyzing now would
                        // answer without them. The fetch re-schedules analysis when done.
                        && !editor.ai_context_pending(note_id);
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
            let (linked_candidates, linked_texts, note_context) = this
                .update_in(cx, |editor, _, _| {
                    let (candidates, texts) = editor.state.linked_candidates_with_texts();
                    (candidates, texts, editor.ai_sidecar())
                })
                .unwrap_or_default();
            let context_fp = sidecar_fingerprint(note_context.as_ref());
            let result = executor
                .spawn(async move {
                    run_job_with_candidates(
                        job_settings,
                        &note,
                        Job::Analyze(None),
                        linked_candidates,
                        linked_texts,
                        note_context,
                        Some(cancel),
                    )
                })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.suggest_busy = false;
                editor.suggest_job = None;
                editor.suggest_source = None;
                let matches = editor.state.settings == settings
                    && job_content_matches(editor.state.note.as_ref(), note_id, &note_markdown);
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
                            editor.analysis_context = Some((note_id, context_fp));
                            // Trivial edits made while the job ran: re-anchor the result.
                            editor.rebase_analysis_onto_current();
                            // Facts that arrived while the job ran: analyze again with them.
                            editor.refresh_analysis_for_context(window, cx);
                        }
                        Err(error) => {
                            editor.status.set_error(t!(
                                "app.ai_error",
                                error = error_text::localize(&error)
                            ));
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
        let preserve_ai = self.suppress_ai_reset;
        let meaningful = ai_gate::is_meaningful_change(&note.markdown, text.as_ref());
        self.discard_live_changes();
        self.doc_cache = None;
        if !preserve_ai && meaningful {
            self.cancel_job();
            self.cancel_suggest_job();
            self.ai_suggestions.clear();
        }
        self.code_output.clear();
        self.annotation_cache = None;
        self.annotations_dirty = true;
        let result = self.state.stage_edit(text.to_string());
        if report(&mut self.status, result, "").is_some() {
            if !preserve_ai && meaningful {
                self.restore_analysis();
            } else if !preserve_ai {
                self.rebase_analysis_onto_current();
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
                    self.state.candidates(mention_query(&text, range.clone())),
                    "",
                )
            });
            self.mention_selected = 0;
            self.schedule_drift(window, cx);
            self.schedule_image_text(window, cx);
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
            let ok = report(&mut self.status, self.state.flush_edit(), "").is_some();
            if ok {
                self.dirty_save = false;
            }
            return ok;
        }
        true
    }

    pub(super) fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let intent = self.ask.read(cx).value().trim().to_owned();
        if intent.is_empty() || !self.flush_editor(cx) {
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
        if !self.state.drift() {
            return;
        }
        let Some(note) = self.state.note.as_ref() else {
            return;
        };
        if self.drift_source.as_ref().is_some_and(|(id, md)| {
            *id == note.id && !ai_gate::is_meaningful_change(md, &note.markdown)
        }) {
            return;
        }
        self.drift_source = Some((note.id, note.markdown.clone()));
        self.revise(None, true, window, cx);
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
                            .map(|h| crate::app_state::display_title(&h.title))
                            .unwrap_or_default();
                        (id, title)
                    })
                    .collect();
                let texts = self.state.candidate_texts(&ids);
                (ids, texts)
            }
        };
        let executor = cx.background_executor().clone();
        let note_context = self.ai_sidecar();
        self.job = Some(cx.spawn_in(window, async move |this, cx| {
            // Dropping this task (Cancel, a newer request, another note) kills the CLI run.
            let cancel = notes_ai::CancelToken::default();
            let _cancel_on_drop = cancel.cancel_on_drop();
            if matches!(job, Job::Revise { debounce: true, .. }) {
                executor.timer(Duration::from_millis(600)).await;
            }
            let job_settings = settings.clone();
            let result = executor
                .spawn(async move {
                    run_job_with_candidates(
                        job_settings,
                        &note,
                        job,
                        extra_candidates,
                        extra_texts,
                        note_context,
                        Some(cancel),
                    )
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
                        if report(&mut editor.status, editor.state.install(*view), "").is_some() {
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
                            editor.status.set_info(t!("app.no_more_suggestions"));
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
                    Err(error) => editor
                        .status
                        .set_error(t!("app.view_failed", error = error_text::localize(&error))),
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
        if report(
            &mut self.status,
            self.state.apply(),
            t!("app.applied_to_note"),
        )
        .is_some()
        {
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
        let default_name = t!("app.export_default_name");
        let path = cx.prompt_for_new_path(&dir, Some(default_name.as_str()));
        cx.spawn_in(window, async move |this, cx| {
            let result = path.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(Ok(Some(path))) => {
                        report(
                            &mut this.status,
                            this.state.export(id, &path),
                            t!("app.exported_markdown"),
                        );
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => this.status.set_error(error_text::localize(&*error)),
                    Err(_) => this.status.set_info(t!("app.export_picker_closed")),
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
            self.doc_cache = Some(EditorDocCache {
                note_id: note.id,
                markdown_hash,
                view_id,
                selection: self.selection.clone(),
                drifted,
                local_suggestions,
            });
        }
    }

    pub(super) fn cached_drifted(&mut self) -> bool {
        self.ensure_doc_cache();
        self.doc_cache.as_ref().is_some_and(|cache| cache.drifted)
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

    fn center(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_context(window, cx);
        let note_present = self.state.note.is_some();
        let active_note_id = self.state.note.as_ref().map(|n| n.id);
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
            t!("app.dependency_cycle", labels = labels)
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
            t!("app.generating_view_tooltip")
        } else {
            t!("app.analyzing_note_tooltip")
        };
        let views_icon_color = if views_panel_open || total_views_count > 0 {
            theme::claude_warm()
        } else {
            theme::ink_secondary()
        };

        let tools_strip = self.render_tools_strip(cx);
        let bell_button = self.render_bell_button(cx);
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
                                .tooltip(t!("app.show_sidebar"))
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
                                .tooltip(t!("app.settings"))
                                .child(icons::icon_sized(icons::SETTINGS, 15.0, theme::ink_muted()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_settings(window, cx)
                                })),
                        )
                    })
                    .when(!self.show_settings && note_present, |left| {
                        left.child(self.render_breadcrumbs(cx))
                    }),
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
                                .single_line()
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
                            .when_some(tools_strip, |right, strip| right.child(strip))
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
                                            Tooltip::new(ai_tooltip.clone()).build(window, cx)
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
                                    .tooltip(t!("app.ask_views"))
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
                            .child(bell_button)
                            .child(
                                Button::new("note-actions-menu")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .size(px(28.))
                                    .px_0()
                                    .rounded(px(theme::RADIUS_MD))
                                    .tooltip(t!("app.note_actions"))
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
        let status_banner = self.status.error_text().map(|err_message| {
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
                        .single_line()
                        .child(err_message),
                )
                .child(
                    Button::new("dismiss-status-error")
                        .label(t!("app.dismiss"))
                        .ghost()
                        .xsmall()
                        .compact()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.status.dismiss();
                            cx.notify();
                        })),
                )
        });

        let root = div()
            .id("editor-pane")
            .relative()
            .min_w_0()
            .flex_1()
            .h_full()
            .bg(theme::canvas())
            .flex()
            .flex_col()
            .child(top_bar)
            .when_some(status_banner, |pane, banner| pane.child(banner))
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
                            .child(t!("app.empty.tagline")),
                    )
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("empty-new")
                                    .label(t!("app.empty.new_note"))
                                    .primary()
                                    .small()
                                    .rounded(px(theme::RADIUS_MD))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.new_note(window, cx)
                                        }),
                                    ),
                            )
                            .child(
                                Button::new("empty-try-example")
                                    .label(t!("app.empty.try_example"))
                                    .custom(theme::subtle_button(cx))
                                    .small()
                                    .rounded(px(theme::RADIUS_MD))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let from = this.state.note.as_ref().map(|n| n.id);
                                        let result = this.state.create_recipe_example();
                                        if let Some(id) = report(&mut this.status, result, "") {
                                            this.nav.visit(from, id);
                                            this.load_editor(window, cx);
                                            this.focus_note_start(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("empty-new-folder")
                                    .label(t!("app.empty.new_folder"))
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

        root.child(self.render_block_editor(editor_width, window, cx))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context_menu = self.render_context_menu(cx);
        let drawer_w = if !self.show_settings && self.state.note.is_some() && self.views_panel {
            theme::DRAWER_WIDTH
        } else {
            0.0
        };
        let tools_card = self.render_tools_card(drawer_w + 72.0, cx);
        let bell_panel = self.render_bell_panel(drawer_w + 12.0, cx);
        let palette = self.render_palette(cx);
        let trash = self.render_trash(cx);
        let provider_guide = self.render_provider_guide(cx);
        let root = div()
            .id("dendrite-root")
            .key_context("Dendrite")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .bg(theme::canvas())
            .font_family(theme::FONT_SANS)
            .text_color(theme::ink());
        Self::bind_actions(root, cx)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.palette.is_some() {
                    cx.stop_propagation();
                    this.close_palette(window, cx);
                } else if this.picker.guide.is_some() {
                    cx.stop_propagation();
                    this.picker.guide = None;
                    cx.notify();
                } else if this.picker.open {
                    cx.stop_propagation();
                    this.close_model_picker();
                    cx.notify();
                } else if this.context.bell_open {
                    cx.stop_propagation();
                    this.context.bell_open = false;
                    cx.notify();
                } else if this.trash_open {
                    cx.stop_propagation();
                    this.trash_open = false;
                    this.refocus_editor(window, cx);
                    cx.notify();
                } else if this.context_menu.take().is_some() {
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
                if event.button == MouseButton::Left && this.blocks.image_resize.is_some() {
                    cx.defer_in(window, Self::finish_image_resize);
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
            .when_some(tools_card, |root, card| root.child(card))
            .when_some(bell_panel, |root, panel| root.child(panel))
            .when_some(context_menu, |root, menu| root.child(menu))
            .when_some(trash, |root, trash| root.child(trash))
            .when_some(provider_guide, |root, guide| root.child(guide))
            .when_some(palette, |root, palette| root.child(palette))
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
        return t!("app.updating");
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

/// Like [`job_source_matches`], but tolerant of cosmetic edits made meanwhile.
fn job_content_matches(note: Option<&Note>, note_id: NoteId, markdown: &str) -> bool {
    note.is_some_and(|note| {
        note.id == note_id && !ai_gate::is_meaningful_change(markdown, &note.markdown)
    })
}

/// Stable hash of the model-facing context sidecar (no timestamps inside).
fn sidecar_fingerprint(sidecar: Option<&serde_json::Value>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    sidecar.map(ToString::to_string).hash(&mut hasher);
    hasher.finish()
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
    !last_suggested.is_some_and(|(id, md)| {
        *id == note.id && !ai_gate::is_meaningful_change(md, &note.markdown)
    })
}

#[cfg(test)]
#[cfg(test)]
fn run_job(
    config: notes_domain::AiRoutingConfig,
    note: &notes_domain::Note,
    job: Job,
) -> std::result::Result<JobResult, AiError> {
    run_job_with_candidates(config, note, job, Vec::new(), HashMap::new(), None, None)
}

fn run_job_with_candidates(
    config: notes_domain::AiRoutingConfig,
    note: &notes_domain::Note,
    job: Job,
    extra_candidates: Vec<(NoteId, String)>,
    candidate_texts: HashMap<NoteId, String>,
    note_context: Option<serde_json::Value>,
    cancel: Option<notes_ai::CancelToken>,
) -> std::result::Result<JobResult, AiError> {
    let compiler = match cancel {
        Some(cancel) => cancellable_compiler(config, cancel),
        None => compiler(config),
    }
    .with_note_context(note_context);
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

/// Keeps annotation rows whose anchor still lies inside `text` (on a char boundary).
fn cache_annotation_offsets(text: &str, rows: Vec<AnnotationRow>) -> Vec<CachedAnnotation> {
    rows.into_iter()
        .filter(|row| text.get(..row.anchor_byte).is_some())
        .map(|row| CachedAnnotation { row })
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

/// The note-link token ending at `cursor`: `@query` (Notion) or `[[query` (Obsidian).
fn mention_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let prefix = text.get(..cursor)?;
    if let Some(open) = prefix.rfind("[[") {
        let query = &prefix[open + 2..];
        if !query.contains(['\n', '[', ']']) && query.chars().count() <= 100 {
            return Some(open..cursor);
        }
    }
    let start = prefix
        .rfind(|ch: char| ch.is_whitespace() || ch == '(' || ch == '[')
        .map_or(0, |offset| {
            offset + prefix[offset..].chars().next().unwrap().len_utf8()
        });
    prefix[start..].starts_with('@').then_some(start..cursor)
}

/// The search text of a mention token, without its `@` or `[[` trigger.
fn mention_query(text: &str, range: Range<usize>) -> &str {
    let token = text.get(range).unwrap_or_default();
    token
        .strip_prefix("[[")
        .or_else(|| token.strip_prefix('@'))
        .unwrap_or(token)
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
    fn wikilink_brackets_open_the_note_picker_like_obsidian() {
        let text = "see [[Trip pl";
        let range = mention_at(text, text.len()).unwrap();
        assert_eq!(range, 4..text.len());
        assert_eq!(mention_query(text, range), "Trip pl");
        assert_eq!(mention_query("x @Fin", 2..6), "Fin");
        // A closed or multi-line wikilink is not an open picker.
        assert_eq!(mention_at("[[Done]] after", 14), None);
        assert_eq!(mention_at("[[a\nb", 5), None);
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
                    origin_lines: Vec::new(),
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
}
