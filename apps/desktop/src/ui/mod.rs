mod code;
mod derived;
pub mod icons;
mod settings;
pub mod theme;

use std::{collections::HashMap, ops::Range, time::Duration};

use gpui::{
    App, AppContext, Bounds, Context, Entity, EntityInputHandler, MouseButton, Pixels,
    SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
};
use notes_ai::{AiError, CompileOutcome};
use notes_domain::{
    AiRoutingConfig, CompiledInlineCalc, InlineCalcKind, Note, NoteId, ProactiveAnalysis,
    ProviderConfig, Suggestion, TaskCategory, ViewSpec,
};
use notes_storage::NoteCandidate;

use crate::app_state::{Desktop, Result, capture_line_snapshots, compiler, merged_annotations};

type InputEntity = Entity<InputState>;

const EDITOR_PAD_X: f32 = 16.0;
const EDITOR_PAD_Y: f32 = 12.0;
const ANNOTATION_GAP_X: f32 = 12.0;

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

enum Job {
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
    ask: InputEntity,
    refine: InputEntity,
    inspector: InputEntity,
    link_search: InputEntity,
    settings: settings::Settings,
    controls: derived::Controls,
    selection: Option<Range<usize>>,
    links: Option<Vec<NoteCandidate>>,
    link_range: Option<Range<usize>>,
    choice: Option<Choice>,
    ai_suggestions: Vec<Suggestion>,
    ai_inline_calcs: Vec<CompiledInlineCalc>,
    ai_calc_snapshots: HashMap<usize, String>,
    sidebar: bool,
    inspecting: bool,
    show_settings: bool,
    confirm_delete: bool,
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
                .placeholder("Start writing…")
        });
        let search = field("Search notes", window, cx);
        let ask = field("Ask Dendrite…", window, cx);
        let refine = field("Refine this view…", window, cx);
        let link_search = field("Find a note to link", window, cx);
        let inspector = cx.new(|cx| InputState::new(window, cx).multi_line(true).rows(12));
        let settings = settings::Settings::new(window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.edit(window, cx);
                }
            }),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&link_search, |this, input, event, cx| {
                if matches!(event, InputEvent::Change) && this.links.is_some() {
                    this.links = report(
                        &mut this.status,
                        this.state.candidates(&input.read(cx).value()),
                        "",
                    );
                    cx.notify();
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
            let _ = entity.update(cx, |editor, cx| {
                editor.flush_editor(cx);
            });
            true
        });
        let mut editor = Self {
            state,
            input,
            search,
            ask,
            refine,
            inspector,
            link_search,
            settings,
            controls: Default::default(),
            selection: None,
            links: None,
            link_range: None,
            choice: None,
            ai_suggestions: vec![],
            ai_inline_calcs: vec![],
            ai_calc_snapshots: HashMap::new(),
            sidebar: true,
            inspecting: false,
            show_settings: false,
            confirm_delete: false,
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
        editor.load_editor(window, cx);
        editor
    }

    fn load_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_save_job();
        self.dirty_save = false;
        self.cancel_job();
        self.cancel_suggest_job();
        self.code_output.clear();
        self.selection = None;
        self.ai_suggestions.clear();
        self.ai_inline_calcs.clear();
        self.ai_calc_snapshots.clear();
        self.last_suggested = None;
        self.links = None;
        self.confirm_delete = false;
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
        if let Some(note) = self.state.note.as_ref()
            && let Ok(Some(analysis)) = self.state.load_ai_cache(note.id, &note.markdown)
        {
            self.ai_calc_snapshots = capture_line_snapshots(&note.markdown, &analysis.inline_calcs);
            self.ai_inline_calcs = analysis.inline_calcs;
            self.ai_suggestions = analysis.suggestions;
            self.last_suggested = Some((note.id, note.markdown.clone()));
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
                if editor.dirty_save {
                    editor.flush_editor(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn cancel_job(&mut self) {
        self.job = None;
        self.busy = false;
        self.choice = None;
    }

    fn cancel_suggest_job(&mut self) {
        self.suggest_job = None;
        self.suggest_busy = false;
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
            let already_suggested = self.state.note.as_ref().is_some_and(|note| {
                self.last_suggested
                    .as_ref()
                    .is_some_and(|(id, md)| *id == note.id && md == &note.markdown)
            });
            if !already_suggested {
                self.cancel_suggest_job();
            }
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
            executor.timer(Duration::from_millis(1100)).await;
            let still_current = this
                .update_in(cx, |editor, _, cx| {
                    let matches = editor
                        .state
                        .note
                        .as_ref()
                        .is_some_and(|n| n.id == note_id && n.markdown == note_markdown);
                    if matches {
                        editor.suggest_busy = true;
                        cx.notify();
                    }
                    matches
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let result = executor
                .spawn(async move { run_job(settings, &note, Job::Analyze(None)) })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.suggest_busy = false;
                editor.suggest_job = None;
                let matches = editor
                    .state
                    .note
                    .as_ref()
                    .is_some_and(|n| n.id == note_id && n.markdown == note_markdown);
                if matches {
                    match result {
                        Ok(JobResult::Analysis(analysis)) => {
                            let _ = editor
                                .state
                                .save_ai_cache(note_id, &note_markdown, &analysis);
                            editor.ai_calc_snapshots =
                                capture_line_snapshots(&note_markdown, &analysis.inline_calcs);
                            editor.ai_suggestions = analysis.suggestions;
                            editor.ai_inline_calcs = analysis.inline_calcs;
                            editor.annotations_dirty = true;
                            editor.last_suggested = Some((note_id, note_markdown));
                        }
                        Err(error) => {
                            editor.status = format!("AI: {error}").into();
                            editor.last_suggested = Some((note_id, note_markdown));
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
        if self.selection != range {
            self.selection = range;
            cx.notify();
        }
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        let Some(note) = &self.state.note else { return };
        if note.markdown == text.as_ref() {
            return;
        }
        self.cancel_job();
        self.cancel_suggest_job();
        self.code_output.clear();
        self.ai_suggestions.clear();
        self.confirm_delete = false;
        self.annotations_dirty = true;
        let result = self.state.stage_edit(text.to_string());
        if report(&mut self.status, result, "Unsaved…").is_some() {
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
            self.schedule_drift(window, cx);
            self.schedule_proactive_suggest(window, cx);
        }
        self.capture_selection(window, cx);
        cx.notify();
    }

    pub(super) fn flush_editor(&mut self, cx: &App) -> bool {
        self.cancel_save_job();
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
            let mut text = self.input.read(cx).value().to_string();
            if text
                .get(range.clone())
                .is_some_and(|token| token.starts_with('@'))
            {
                text.replace_range(range, &link);
                self.input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            }
        } else {
            self.input
                .update(cx, |input, cx| input.insert(link, window, cx));
        }
        self.edit(window, cx);
        self.links = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn refine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let instruction = self.refine.read(cx).value().trim().to_owned();
        if !instruction.is_empty() {
            self.revise(Some(instruction), false, window, cx);
        }
    }

    fn schedule_drift(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn run(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.state.note.clone() else {
            return;
        };
        let note_id = note.id;
        let note_markdown = note.markdown.clone();
        self.cancel_job();
        self.busy = true;
        let settings = self.state.settings.clone();
        let executor = cx.background_executor().clone();
        self.job = Some(cx.spawn_in(window, async move |this, cx| {
            if matches!(job, Job::Revise { debounce: true, .. }) {
                executor.timer(Duration::from_millis(600)).await;
            }
            let result = executor
                .spawn(async move { run_job(settings, &note, job) })
                .await;
            let _ = this.update_in(cx, |editor, _, cx| {
                editor.busy = false;
                match result {
                    Ok(JobResult::View(view)) => {
                        if report(&mut editor.status, editor.state.install(*view), "").is_some() {
                            editor.inspecting = false;
                            editor.controls.clear();
                        }
                    }
                    Ok(JobResult::Choice(choice)) => editor.choice = Some(*choice),
                    Ok(JobResult::Analysis(analysis)) => {
                        if analysis.suggestions.is_empty() && analysis.inline_calcs.is_empty() {
                            editor.status = "No additional suggestions".into();
                        }
                        let _ = editor
                            .state
                            .save_ai_cache(note_id, &note_markdown, &analysis);
                        let current_text = editor
                            .state
                            .note
                            .as_ref()
                            .map(|note| note.markdown.as_str())
                            .unwrap_or("");
                        editor.ai_calc_snapshots =
                            capture_line_snapshots(current_text, &analysis.inline_calcs);
                        editor.ai_suggestions = analysis.suggestions;
                        editor.ai_inline_calcs = analysis.inline_calcs;
                        editor.annotations_dirty = true;
                        if editor
                            .state
                            .note
                            .as_ref()
                            .is_some_and(|n| n.id == note_id && n.markdown == note_markdown)
                        {
                            editor.last_suggested = Some((note_id, note_markdown));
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

    fn apply_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        if !self.flush_editor(cx) {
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

    fn create_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.flush_editor(cx) && report(&mut self.status, self.state.create(), "").is_some() {
            self.show_settings = false;
            self.load_editor(window, cx);
        }
        cx.notify();
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value();
        let notes = self.state.notes(&query).unwrap_or_else(|error| {
            self.status = error.to_string().into();
            Vec::new()
        });
        let rows: Vec<_> = notes
            .into_iter()
            .map(|(id, title)| {
                let preview = self.state.note_preview(id);
                let preview = if preview.is_empty() {
                    "No additional text".to_owned()
                } else {
                    preview.to_owned()
                };
                (id, title, preview)
            })
            .collect();
        let active_id = self.state.note.as_ref().map(|note| note.id);

        div()
            .w(px(theme::SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(theme::paper_2())
            .border_r_1()
            .border_color(theme::rule())
            .flex()
            .flex_col()
            // Top header: search + compact + New
            .child(
                div()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(Input::new(&self.search).small().cleanable(true)),
                    )
                    .child(
                        Button::new("new")
                            .primary()
                            .small()
                            .tooltip("New note")
                            .size_6()
                            .px_0()
                            .child(icons::icon(icons::PLUS, theme::accent_ink()))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create_note(window, cx)),
                            ),
                    ),
            )
            // Scrollable notes list
            .child(
                div()
                    .id("notes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows.into_iter().map(|(id, title, preview)| {
                        let active = active_id == Some(id);
                        div()
                            .id(SharedString::from(format!("note-{}", id.0)))
                            .relative()
                            .cursor_pointer()
                            .rounded(px(theme::RADIUS_MD))
                            .px_3()
                            .py_2()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .when(active, |row| row.bg(theme::paper_3()))
                            .when(!active, |row| row.hover(|style| style.bg(theme::paper_3())))
                            .when(active, |row| {
                                row.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_1p5()
                                        .bottom_1p5()
                                        .w(px(2.))
                                        .rounded(px(1.))
                                        .bg(theme::accent()),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.flush_editor(cx)
                                    && report(&mut this.status, this.state.open(id), "").is_some()
                                {
                                    this.show_settings = false;
                                    this.load_editor(window, cx);
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_semibold()
                                    .text_color(theme::ink())
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::muted())
                                    .truncate()
                                    .child(preview),
                            )
                    })),
            )
            // Quiet bottom utility bar
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::rule())
                    .px_3()
                    .py_2p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                Button::new("settings")
                                    .label("Settings")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .px_1()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_settings(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("export")
                                    .label("Export .md")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .px_1()
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.export(window, cx)),
                                    ),
                            ),
                    )
                    .when(!self.status.is_empty(), |bar| {
                        bar.child(
                            div()
                                .px_1()
                                .text_size(px(11.))
                                .text_color(theme::muted())
                                .truncate()
                                .child(self.status.clone()),
                        )
                    }),
            )
    }

    fn center(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note_present = self.state.note.is_some();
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
        let text = self.input.read(cx).value();
        let ai_pending = self.suggest_job.is_some() || self.suggest_busy || self.busy;
        let inline_annotations = merged_annotations(
            &text,
            &self.ai_inline_calcs,
            &self.ai_calc_snapshots,
            ai_pending,
        );
        let cycle = self.state.cycles.first().map(|cycle| {
            let labels = cycle
                .path
                .iter()
                .map(|id| id.0.to_string().chars().take(8).collect::<String>())
                .collect::<Vec<_>>()
                .join(" → ");
            format!("Dependency cycle: {labels}")
        });
        let clay = theme::clay_button(cx);

        // Minimalist 44px top navbar: sidebar toggle | Ask Dendrite + Generate + Suggest | note actions
        let top_bar = div()
            .h(px(theme::TOP_BAR_HEIGHT))
            .flex_shrink_0()
            .bg(theme::paper())
            .border_b_1()
            .border_color(theme::rule())
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .child(
                        Button::new("sidebar-toggle")
                            .tooltip(if self.sidebar {
                                "Hide sidebar"
                            } else {
                                "Show sidebar"
                            })
                            .ghost()
                            .small()
                            .compact()
                            .size_6()
                            .px_0()
                            .child(icons::icon(icons::PANEL_LEFT, theme::ink_2()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar = !this.sidebar;
                                this.annotations_dirty = true;
                                cx.notify();
                            })),
                    )
                    .when(!self.sidebar, |left| {
                        left.child(
                            Button::new("settings-toggle")
                                .label("Settings")
                                .ghost()
                                .small()
                                .compact()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_settings(window, cx)
                                })),
                        )
                    })
                    .when_some(cycle, |left, message| {
                        left.child(
                            div()
                                .bg(theme::tint_clay())
                                .text_color(theme::clay_ink())
                                .rounded(px(theme::RADIUS_PILL))
                                .px_2()
                                .py_0p5()
                                .text_xs()
                                .font_medium()
                                .truncate()
                                .child(message),
                        )
                    }),
            )
            .when(!self.show_settings && note_present, |bar| {
                bar.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .max_w(px(520.))
                        .mx_auto()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().min_w_0().flex_1().child(Input::new(&self.ask).small()))
                        .child(
                            Button::new("generate")
                                .primary()
                                .small()
                                .size_6()
                                .px_0()
                                .tooltip("Generate view")
                                .child(icons::icon(icons::SEND, theme::accent_ink()))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.generate(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("suggest-ai")
                                .label("Suggest")
                                .ghost()
                                .small()
                                .compact()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.flush_editor(cx) {
                                        this.run(Job::Analyze(this.selection.clone()), window, cx);
                                    }
                                })),
                        ),
                )
            })
            .when(!self.show_settings && note_present, |bar| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .child(
                            Button::new("link-note")
                                .label("Link note")
                                .ghost()
                                .small()
                                .compact()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.links.take().is_none() {
                                        this.link_range = None;
                                        this.links = report(
                                            &mut this.status,
                                            this.state.candidates(""),
                                            "",
                                        );
                                        this.link_search.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                            input.focus(window, cx);
                                        });
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(!self.confirm_delete, |actions| {
                            actions.child(
                                Button::new("delete")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .size_6()
                                    .px_0()
                                    .tooltip("Delete note")
                                    .child(icons::icon(icons::TRASH, theme::ink_2()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete = this.state.note.is_some();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(self.confirm_delete, |actions| {
                            actions
                                .child(
                                    Button::new("delete")
                                        .label("Confirm delete")
                                        .custom(clay)
                                        .small()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if this.state.note.is_some()
                                                && this.flush_editor(cx)
                                                && report(
                                                    &mut this.status,
                                                    this.state.delete(),
                                                    "Note deleted",
                                                )
                                                .is_some()
                                            {
                                                this.load_editor(window, cx);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("cancel-delete")
                                        .label("Cancel")
                                        .ghost()
                                        .small()
                                        .compact()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_delete = false;
                                            cx.notify();
                                        })),
                                )
                        }),
                )
            });

        let mut root = div()
            .id("editor-pane")
            .min_w_0()
            .flex_1()
            .h_full()
            .bg(theme::paper())
            .flex()
            .flex_col()
            .child(top_bar);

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
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::muted())
                            .child("Create a note to start writing."),
                    )
                    .child(
                        Button::new("empty-new")
                            .label("+ New note")
                            .primary()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create_note(window, cx)),
                            ),
                    ),
            );
        }

        let has_pills = !suggestions.is_empty() || !self.state.pinned.is_empty();
        let has_dock =
            has_pills || self.suggest_busy || self.links.is_some() || self.choice.is_some();
        let active_view_id = self.state.view.as_ref().map(|view| view.id);
        let moss_pill = theme::pill_button(true, cx);
        let neutral_pill = theme::pill_button(false, cx);

        if !inline_annotations.is_empty() && self.annotations_dirty {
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
                    .into_iter()
                    .filter_map(|row| {
                        let utf16 = utf8_to_utf16_offset(&text, row.anchor_byte);
                        let bounds =
                            input.bounds_for_range(utf16..utf16, Bounds::default(), window, cx)?;
                        if bounds.origin.x <= px(0.) {
                            return None;
                        }
                        let top = px(EDITOR_PAD_Y) + (bounds.origin.y - visible_top);
                        let left = px(EDITOR_PAD_X) + bounds.origin.x + px(ANNOTATION_GAP_X);
                        let label = format_annotation_label(
                            row.kind,
                            &row.display,
                            row.ends_with_equals,
                            row.is_loading,
                        );
                        Some(PositionedAnnotation {
                            line: row.line,
                            left,
                            top,
                            height: bounds.size.height,
                            kind: row.kind,
                            label,
                            expression: row.expression,
                            display: row.display,
                            is_error: row.is_error,
                            is_ai: row.is_ai,
                            is_loading: row.is_loading,
                        })
                    })
                    .collect()
            })
        };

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
                    let sidebar_w = if self.sidebar {
                        theme::SIDEBAR_WIDTH
                    } else {
                        0.0
                    };
                    let drawer_w = if self.state.view.is_some() {
                        theme::DRAWER_WIDTH
                    } else {
                        0.0
                    };
                    let max_left =
                        (window.viewport_size().width - px(sidebar_w + drawer_w + 376.0))
                            .max(px(EDITOR_PAD_X));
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

        let mut canvas = div()
            .id("writing-canvas")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("markdown")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .on_key_up(
                        cx.listener(|this, _, window, cx| this.capture_selection(window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.inspected_annotation.take().is_some() {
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
                                        let (bg, fg) = if is_loading {
                                            (theme::paper_2(), theme::muted())
                                        } else if pill.is_error
                                            || pill.kind == InlineCalcKind::Notice
                                        {
                                            (theme::tint_clay(), theme::clay_ink())
                                        } else {
                                            (theme::tint_moss(), theme::ink())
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
                                                    .h(px(17.))
                                                    .flex()
                                                    .items_center()
                                                    .bg(bg)
                                                    .when(is_loading, |s| {
                                                        s.border_1()
                                                            .border_color(theme::rule())
                                                            .font_normal()
                                                    })
                                                    .when(!is_loading, |s| {
                                                        s.cursor_pointer()
                                                            .font_semibold()
                                                            .hover(|s| s.bg(theme::paper_3()))
                                                            .when(is_inspected, |s| {
                                                                s.border_1()
                                                                    .border_color(theme::accent())
                                                            })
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
                                                                this.inspected_annotation = None;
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
                                     (left, top, kind, expression, display, is_error, is_ai)| {
                                        overlay.child(
                                            div()
                                                .id("formula-inspector")
                                                .absolute()
                                                .left(left)
                                                .top(top)
                                                .max_w(px(360.))
                                                .bg(theme::paper_2())
                                                .border_1()
                                                .border_color(theme::rule_2())
                                                .rounded(px(theme::RADIUS_MD))
                                                .p_3()
                                                .flex()
                                                .flex_col()
                                                .gap_1p5()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    |_, _, cx| cx.stop_propagation(),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_3()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme::muted())
                                                                .child(annotation_inspector_title(
                                                                    kind, is_ai,
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("close-formula-inspector")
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
                                                                || kind == InlineCalcKind::Notice
                                                            {
                                                                theme::clay_ink()
                                                            } else {
                                                                theme::accent()
                                                            },
                                                        )
                                                        .child(display),
                                                ),
                                        )
                                    },
                                ),
                        )
                    }),
            );

        if let Some(code) = self.code_panel(cx) {
            canvas = canvas.child(
                div()
                    .id("code-strip")
                    .flex_shrink_0()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(theme::rule())
                    .px_4()
                    .py_2()
                    .child(code),
            );
        }

        if has_dock {
            let mut dock = div()
                .id("conditional-dock")
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme::rule())
                .px_4()
                .py_2()
                .flex()
                .flex_col()
                .gap_2();

            if has_pills || self.suggest_busy {
                dock = dock.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .children(self.state.pinned.iter().map(|spec| {
                            let id = spec.id;
                            let active = active_view_id == Some(id);
                            Button::new(SharedString::from(format!("pinned-{}", id.0)))
                                .label(spec.label.clone())
                                .custom(if active { moss_pill } else { neutral_pill })
                                .xsmall()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.cancel_job();
                                    this.controls.clear();
                                    this.inspecting = false;
                                    report(&mut this.status, this.state.show_pinned(id), "");
                                    this.schedule_drift(window, cx);
                                    cx.notify();
                                }))
                        }))
                        .children(suggestions.into_iter().map(|suggestion| {
                            let mut button = Button::new(SharedString::from(suggestion.id))
                                .label(suggestion.label)
                                .custom(moss_pill)
                                .xsmall()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_job();
                                    this.controls.clear();
                                    this.inspecting = false;
                                    report(
                                        &mut this.status,
                                        this.state.install(suggestion.view.clone()),
                                        "",
                                    );
                                    cx.notify();
                                }));
                            if !suggestion.description.trim().is_empty() {
                                button = button.tooltip(suggestion.description);
                            }
                            button
                        }))
                        .when(self.suggest_busy, |row| {
                            row.child(
                                Button::new("cancel-suggest")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .cursor_pointer()
                                    .tooltip("Cancel AI analysis")
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::muted())
                                            .child("Thinking…  ×"),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_suggest_job();
                                        cx.notify();
                                    })),
                            )
                        }),
                );
            }

            if let Some(links) = self.links.clone() {
                dock = dock.child(
                    div()
                        .bg(theme::paper_2())
                        .border_1()
                        .border_color(theme::rule())
                        .rounded(px(theme::RADIUS_MD))
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme::muted())
                                        .child("Link a note"),
                                )
                                .child(
                                    Button::new("close-links")
                                        .label("Close")
                                        .ghost()
                                        .xsmall()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.links = None;
                                            this.link_range = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(self.link_range.is_none(), |picker| {
                            picker.child(Input::new(&self.link_search).small())
                        })
                        .when(links.is_empty(), |picker| {
                            picker.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::muted())
                                    .child("No matching notes"),
                            )
                        })
                        .child(div().flex().flex_col().gap_1().children(
                            links.into_iter().map(|candidate| {
                                let short_id = candidate.id.0.to_string()[..8].to_owned();
                                let title = candidate.title.clone();
                                div()
                                    .id(SharedString::from(format!("link-{}", candidate.id.0)))
                                    .cursor_pointer()
                                    .rounded(px(theme::RADIUS_SM))
                                    .px_2()
                                    .py_1p5()
                                    .hover(|style| style.bg(theme::paper_3()))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.choose_link(candidate.clone(), window, cx)
                                    }))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(theme::ink())
                                            .truncate()
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(SharedString::from("monospace"))
                                            .text_color(theme::muted())
                                            .child(short_id),
                                    )
                            }),
                        )),
                );
            }

            if let Some(choice) = &self.choice {
                dock = dock.child(
                    div()
                        .bg(theme::paper_2())
                        .border_1()
                        .border_color(theme::rule())
                        .rounded(px(theme::RADIUS_MD))
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(theme::ink())
                                .child(format!("Which note is “{}”?", choice.mention)),
                        )
                        .child(div().flex().flex_col().gap_1().children(
                            choice.options.iter().map(|(id, title)| {
                                let id = *id;
                                let short_id = id.0.to_string()[..8].to_owned();
                                div()
                                    .id(SharedString::from(format!("choose-{}", id.0)))
                                    .cursor_pointer()
                                    .rounded(px(theme::RADIUS_SM))
                                    .px_2()
                                    .py_1p5()
                                    .hover(|style| style.bg(theme::paper_3()))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(choice) = this.choice.take() {
                                            let candidates = choice
                                                .candidates
                                                .into_iter()
                                                .filter(|(candidate, _)| {
                                                    *candidate == id
                                                        || !choice
                                                            .options
                                                            .iter()
                                                            .any(|(other, _)| other == candidate)
                                                })
                                                .collect();
                                            this.run(
                                                Job::Compile {
                                                    intent: choice.intent,
                                                    selection: choice.selection,
                                                    candidates,
                                                },
                                                window,
                                                cx,
                                            );
                                        }
                                    }))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(theme::ink())
                                            .truncate()
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(SharedString::from("monospace"))
                                            .text_color(theme::muted())
                                            .child(short_id),
                                    )
                            }),
                        )),
                );
            }

            canvas = canvas.child(dock);
        }

        root = root.child(canvas);
        root
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .bg(theme::paper())
            .text_color(theme::ink())
            .when(self.sidebar, |root| root.child(self.sidebar(cx)))
            .child(self.center(window, cx))
            .when(!self.show_settings && self.state.view.is_some(), |root| {
                root.child(self.derived(window, cx))
            })
    }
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
    let start = prefix.rfind(char::is_whitespace).map_or(0, |offset| {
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

        let rows = merged_annotations(note, &ai_calcs, &HashMap::new(), false);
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
        assert_eq!(&note[..rows[1].anchor_byte], "2 + 2 =\nHow much is 30 USD in COP?");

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
