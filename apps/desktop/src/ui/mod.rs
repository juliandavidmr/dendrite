mod code;
mod context_menu;
mod derived;
pub mod icons;
mod inline;
mod live;
mod settings;
mod sidebar;
pub mod theme;

use std::{
    collections::{HashMap, HashSet, VecDeque},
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
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use notes_ai::{AiError, CompileOutcome};
use notes_domain::{
    AiRoutingConfig, CompiledInlineCalc, FolderId, InlineCalcKind, Note, NoteId, ProactiveAnalysis,
    ProviderConfig, Suggestion, TaskCategory, ViewSpec,
};
use notes_storage::NoteCandidate;

use crate::app_state::{
    AnnotationRow, Desktop, InlineCalcSnapshot, Result, capture_line_snapshots, compiler,
    merged_annotations,
};
use context_menu::{ContextMenuState, ContextMenuTarget};
use sidebar::FolderDraftMode;

type InputEntity = Entity<InputState>;

const EDITOR_PAD_X: f32 = 20.0;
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
    input: InputEntity,
    search: InputEntity,
    folder_input: InputEntity,
    ask: InputEntity,
    refine: InputEntity,
    inspector: InputEntity,
    settings: settings::Settings,
    controls: derived::Controls,
    live: live::LiveState,
    view_visibility: inline::ViewVisibility,
    view_placement_override: Option<inline::ViewPlacement>,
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
    expanded_folders: HashSet<FolderId>,
    expanded_notes: HashSet<NoteId>,
    folder_draft: Option<FolderDraftMode>,
    context_menu: Option<ContextMenuState>,
    sidebar: bool,
    views_panel: bool,
    inspecting: bool,
    show_settings: bool,
    annotations_dirty: bool,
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
            input,
            search,
            folder_input,
            ask,
            refine,
            inspector,
            settings,
            controls: Default::default(),
            live: Default::default(),
            view_visibility: inline::ViewVisibility::Expanded,
            view_placement_override: None,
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
            expanded_folders: HashSet::new(),
            expanded_notes: HashSet::new(),
            folder_draft: None,
            context_menu: None,
            sidebar: true,
            views_panel: false,
            inspecting: false,
            show_settings: false,
            annotations_dirty: true,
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
        self.view_visibility = inline::ViewVisibility::Expanded;
        self.view_placement_override = None;
        self.views_panel = matches!(
            self.effective_view_placement(),
            Some(inline::ViewPlacement::Drawer)
        );
        self.annotations_dirty = true;
    }

    fn load_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_live_changes();
        self.view_visibility = inline::ViewVisibility::Expanded;
        self.view_placement_override = None;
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
        self.links = None;
        self.link_range = None;
        self.mention_selected = 0;
        self.context_menu = None;
        self.annotations_dirty = true;
        self.inspected_annotation = None;
        self.inspecting = false;
        self.controls.clear();
        let text = self
            .state
            .note
            .as_ref()
            .map(|note| note.markdown.clone())
            .unwrap_or_default();
        if let Some(note_id) = self.state.note.as_ref().map(|note| note.id)
            && let Ok(Some(analysis)) = self.state.load_ai_cache(note_id, &text)
        {
            self.remember_analysis(note_id, text.clone(), analysis);
        }
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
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
                editor.flush_editor(cx);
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
                        && job_source_matches(
                            editor.state.note.as_ref(),
                            &editor.input.read(cx).value(),
                            note_id,
                            &note_markdown,
                        );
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
            let result = executor
                .spawn(async move { run_job(job_settings, &note, Job::Analyze(None)) })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.suggest_busy = false;
                editor.suggest_job = None;
                let matches = editor.state.settings == settings
                    && job_source_matches(
                        editor.state.note.as_ref(),
                        &editor.input.read(cx).value(),
                        note_id,
                        &note_markdown,
                    );
                if matches {
                    match result {
                        Ok(JobResult::Analysis(analysis)) => {
                            let _ = editor
                                .state
                                .save_ai_cache(note_id, &note_markdown, &analysis);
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
        let text = self.input.read(cx).value();
        let Some(note) = &self.state.note else { return };
        if note.markdown == text.as_ref() {
            return;
        }
        self.discard_live_changes();
        self.cancel_job();
        self.cancel_suggest_job();
        self.code_output.clear();
        self.ai_suggestions.clear();
        self.annotation_cache = None;
        self.annotations_dirty = true;
        let result = self.state.stage_edit(text.to_string());
        if report(&mut self.status, result, "Unsaved…").is_some() {
            self.restore_analysis();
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
            self.schedule_proactive_suggest(window, cx);
        }
        self.capture_selection(window, cx);
        cx.notify();
    }

    pub(super) fn flush_editor(&mut self, cx: &App) -> bool {
        self.cancel_save_job();
        if report(&mut self.status, self.state.flush_controls(), "").is_none() {
            return false;
        }
        let text = self.input.read(cx).value();
        let text_changed = self
            .state
            .note
            .as_ref()
            .is_some_and(|note| note.markdown != text.as_ref());
        if text_changed
            && report(
                &mut self.status,
                self.state.stage_edit(text.to_string()),
                "",
            )
            .is_none()
        {
            return false;
        }
        if text_changed {
            self.cancel_job();
            self.cancel_suggest_job();
            self.ai_suggestions.clear();
            self.annotation_cache = None;
            self.annotations_dirty = true;
            self.restore_analysis();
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
        let executor = cx.background_executor().clone();
        self.job = Some(cx.spawn_in(window, async move |this, cx| {
            if matches!(job, Job::Revise { debounce: true, .. }) {
                executor.timer(Duration::from_millis(600)).await;
            }
            let job_settings = settings.clone();
            let result = executor
                .spawn(async move { run_job(job_settings, &note, job) })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.busy = false;
                editor.job = None;
                if editor.state.settings != settings
                    || !job_source_matches(
                        editor.state.note.as_ref(),
                        &editor.input.read(cx).value(),
                        note_id,
                        &note_markdown,
                    )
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
                        if analysis.suggestions.is_empty() && analysis.inline_calcs.is_empty() {
                            editor.status = "No additional suggestions".into();
                        }
                        if selected_analysis {
                            editor.install_analysis(&note_markdown, analysis);
                        } else {
                            let _ = editor
                                .state
                                .save_ai_cache(note_id, &note_markdown, &analysis);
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

    fn export(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(id) = self.state.note.as_ref().map(|note| note.id) else {
            return;
        };
        self.export_note_by_id(id, window, cx);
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

    pub(super) fn collected_suggestions(&self) -> Vec<Suggestion> {
        let mut suggestions = self.state.suggestions(self.selection.clone());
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
                    merged_annotations(
                        text,
                        &self.ai_inline_calcs,
                        &self.ai_calc_snapshots,
                        ai_pending,
                    ),
                ),
            });
        }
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
            theme::SIDEBAR_WIDTH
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
        let views_icon_color = if views_panel_open {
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
                                    .size(px(28.))
                                    .px_0()
                                    .rounded(px(theme::RADIUS_MD))
                                    .when(views_panel_open, |b| b.bg(theme::sidebar_active()))
                                    .tooltip("Ask Dendrite & views")
                                    .child(icons::icon_sized(
                                        icons::SPARKLES,
                                        15.0,
                                        views_icon_color,
                                    ))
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

        if self.annotations_dirty {
            self.annotations_dirty = false;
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

        let micro = self.render_numeric_overlay(editor_width, &positioned_annotations, window, cx);
        let live_card = self.render_inline_view(window, cx);
        // Keep a short document's card directly after its last line, not at the window edge.
        let content_height = live_card.as_ref().and_then(|_| {
            self.input.update(cx, |input, cx| {
                let end = input.text().len_utf16();
                let last = input.bounds_for_range(end..end, Bounds::default(), window, cx)?;
                let first = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
                let height = last.origin.y - first.origin.y + last.size.height;
                let rows = input.text().offset_to_point(input.text().len()).row + 1;
                // Offscreen ranges may return the layout origin.
                (last.origin.x > px(0.) && height >= last.size.height * rows as f32)
                    .then_some(height + px(2. * EDITOR_PAD_Y + 8.))
            })
        });
        let mut canvas =
            div()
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
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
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
                        .when_some(micro, |wrap, overlay| wrap.child(overlay))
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

        if let Some(card) = live_card {
            canvas = canvas.child(card);
        }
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
        // Outer organic dual-arc orbit with gentle sinusoidal wobble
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
                        let angle = delta + 0.06 * (delta * std::f32::consts::TAU).sin();
                        icon.with_transformation(Transformation::rotate(rotation_turn(angle)))
                    },
                ),
            ),
        )
        // Counter-rotating tilted orbital ellipse that breathes in scale
        .child(
            div().absolute().inset_0().child(
                icons::icon_sized(
                    icons::AI_ORBIT_INNER,
                    18.0,
                    theme::claude_warm().opacity(0.28),
                )
                .with_animation(
                    "ai-orbit-inner",
                    Animation::new(Duration::from_millis(3600)).repeat(),
                    |icon, delta| {
                        let breath = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                        let scale = 0.90 + 0.14 * breath;
                        icon.with_transformation(
                            Transformation::rotate(rotation_turn(1.0 - delta))
                                .with_scaling(size(scale, scale)),
                        )
                    },
                ),
            ),
        )
        // Echo 45-degree offset counter-rotating Bezier star (4 <-> 8 point bloom)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    icons::icon_sized(icons::AI_BLOOM, 10.0, theme::claude_warm()).with_animation(
                        "ai-bloom-echo-xf",
                        Animation::new(Duration::from_millis(2200)).repeat(),
                        |icon, delta| {
                            let echo = 0.5 + 0.5 * (delta * std::f32::consts::TAU).cos();
                            let scale = 0.65 + 0.38 * echo;
                            icon.with_transformation(
                                Transformation::rotate(rotation_turn(0.125 - delta * 0.25))
                                    .with_scaling(size(scale, scale)),
                            )
                        },
                    ),
                )
                .with_animation(
                    "ai-bloom-echo-op",
                    Animation::new(Duration::from_millis(2200)).repeat(),
                    |el, delta| {
                        let echo = 0.5 + 0.5 * (delta * std::f32::consts::TAU).cos();
                        el.opacity(0.16 + 0.34 * echo)
                    },
                ),
        )
        // Primary breathing Bezier star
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
                            let scale = 0.76 + 0.30 * breath;
                            icon.with_transformation(
                                Transformation::rotate(rotation_turn(delta * 0.5))
                                    .with_scaling(size(scale, scale)),
                            )
                        },
                    ),
                )
                .with_animation(
                    "ai-bloom-main-op",
                    Animation::new(Duration::from_millis(2200)).repeat(),
                    |el, delta| {
                        let breath = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                        el.opacity(0.55 + 0.40 * breath)
                    },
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

fn job_source_matches(
    note: Option<&Note>,
    editor_text: &str,
    note_id: NoteId,
    markdown: &str,
) -> bool {
    editor_text == markdown
        && note.is_some_and(|note| note.id == note_id && note.markdown == markdown)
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

fn run_job(
    config: notes_domain::AiRoutingConfig,
    note: &notes_domain::Note,
    job: Job,
) -> std::result::Result<JobResult, AiError> {
    let compiler = compiler(config);
    match job {
        Job::Analyze(selection) => {
            let mut analysis = compiler.analyze_note(note, selection)?;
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
        } => match compiler.compile_view_spec(note, &intent, selection.clone(), &candidates)? {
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

        assert!(job_source_matches(
            Some(&rich),
            &rich.markdown,
            rich.id,
            &rich.markdown,
        ));
        assert!(!job_source_matches(
            Some(&rich),
            "Monthly rent $1300, utilities $150",
            rich.id,
            &rich.markdown,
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
