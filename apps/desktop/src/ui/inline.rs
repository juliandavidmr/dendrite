use gpui::{
    AnyElement, Bounds, Context, EntityInputHandler, Focusable, KeyDownEvent, MouseButton, Pixels,
    SharedString, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable, RopeExt, Selectable, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::Input,
};

use notes_domain::{ExtractionRule, SourceBinding, ViewPrimitive, ViewSpec};

use super::{
    EDITOR_PAD_X, EDITOR_PAD_Y, Editor, InputEntity, PositionedAnnotation, derived, icons, live,
    theme,
};
use crate::bindings::{self, DocumentModel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LensMode {
    Embedded,
    Floating,
    Collapsed,
    Drawer,
    Hidden,
}

pub(super) fn default_lens_mode(primitive: &ViewPrimitive) -> LensMode {
    fn inspect(primitive: &ViewPrimitive) -> (bool, usize) {
        match primitive {
            ViewPrimitive::Table { .. }
            | ViewPrimitive::SimpleChart { .. }
            | ViewPrimitive::GroupedList { .. } => (true, 1),
            ViewPrimitive::Stack { children, .. } => {
                children.iter().fold((false, 0), |(dense, count), child| {
                    let (child_dense, child_count) = inspect(child);
                    (dense || child_dense, count + child_count)
                })
            }
            _ => (false, 1),
        }
    }

    let (dense, leaf_count) = inspect(primitive);
    if dense || leaf_count > 8 {
        LensMode::Drawer
    } else {
        LensMode::Embedded
    }
}

pub(super) fn resolve_anchor_line(spec: &ViewSpec, markdown: &str, model: &DocumentModel) -> usize {
    source_row(spec, markdown.lines().count(), model).unwrap_or_else(|| {
        markdown
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .last()
            .map_or(0, |(line, _)| line)
    })
}

fn source_row(spec: &ViewSpec, lines: usize, model: &DocumentModel) -> Option<usize> {
    let last_idx = lines.checked_sub(1)?;
    if let Some(line) = spec.anchor_line.filter(|line| *line <= last_idx) {
        return Some(line);
    }
    let mut bound = None;
    collect_bound_lines(&spec.primitive, model, &mut bound);
    if bound.is_none()
        && spec
            .extraction_rules
            .iter()
            .any(|rule| matches!(rule, ExtractionRule::TableRows { .. }))
    {
        bound = model.table_cells.iter().map(|cell| cell.line).max();
    }
    bound.map(|line| line.min(last_idx))
}

fn collect_bound_lines(
    primitive: &ViewPrimitive,
    model: &DocumentModel,
    max_line: &mut Option<usize>,
) {
    let mut record = |line: usize| {
        *max_line = Some(max_line.map_or(line, |prev| prev.max(line)));
    };
    match primitive {
        ViewPrimitive::Stack { children, .. } => {
            for child in children {
                collect_bound_lines(child, model, max_line);
            }
        }
        ViewPrimitive::Slider {
            id, label, bind, ..
        }
        | ViewPrimitive::Select {
            id, label, bind, ..
        }
        | ViewPrimitive::RadioGroup {
            id, label, bind, ..
        }
        | ViewPrimitive::TextInput {
            id, label, bind, ..
        }
        | ViewPrimitive::Checkbox {
            id, label, bind, ..
        } => match bind {
            Some(SourceBinding::TableCell { row_key, column }) => {
                if let Some(cell) = model.match_table_cell(row_key, column) {
                    record(cell.line);
                }
            }
            Some(SourceBinding::ChecklistItem { index }) => {
                if let Some(item) = model.match_checklist(*index) {
                    record(item.line);
                }
            }
            _ => {
                if let Some(input) = model.match_binding(bind.as_ref(), id, label) {
                    record(input.line);
                }
            }
        },
        _ => {}
    }
}

fn format_step_label(step: f64, format: bindings::NumberFormat) -> String {
    if step.fract().abs() < 1e-9 && step >= 1.0 {
        let mut fmt = format;
        fmt.decimals = 0;
        fmt.leading_plus = false;
        fmt.leading_zero_width = None;
        notes_eval::format_number(step, fmt)
    } else {
        let s = format!("{step:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

pub(super) struct ExactNumberEdit {
    key: String,
    label: String,
    field: InputEntity,
    return_to: InputEntity,
}

fn exact_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if !text
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b'+' | b'-'))
    {
        return None;
    }
    let value: f64 = text.replace(',', ".").parse().ok()?;
    value.is_finite().then_some(value)
}

fn metric_changes(
    before: &notes_eval::EvaluatedView,
    after: &notes_eval::EvaluatedView,
    rows: &mut Vec<String>,
) {
    use notes_eval::EvaluatedView;
    match (before, after) {
        (
            EvaluatedView::Metric {
                label,
                value: old,
                unit,
            },
            EvaluatedView::Metric { value: new, .. },
        ) if old != new => {
            let unit = unit.as_deref().map_or(String::new(), |u| format!(" {u}"));
            rows.push(format!(
                "{label}: {} → {}{unit}",
                crate::app_state::scalar(old),
                crate::app_state::scalar(new)
            ));
        }
        (
            EvaluatedView::Stack { children: old, .. },
            EvaluatedView::Stack { children: new, .. },
        ) => {
            for (old, new) in old.iter().zip(new) {
                metric_changes(old, new, rows);
            }
        }
        _ => {}
    }
}

impl Editor {
    pub(super) fn effective_lens_mode(&self) -> Option<LensMode> {
        self.state.view.as_ref().map(|spec| {
            self.lens_mode
                .unwrap_or_else(|| default_lens_mode(&spec.primitive))
        })
    }

    pub(super) fn set_lens_mode(&mut self, mode: LensMode) {
        if matches!(mode, LensMode::Embedded | LensMode::Floating) {
            self.last_open_lens = mode;
        }
        self.lens_mode = Some(mode);
        self.controls.clear();
        self.annotations_dirty = true;
        match mode {
            LensMode::Drawer => {
                self.views_panel = true;
                self.split_canvas = None;
            }
            LensMode::Embedded => {
                self.views_panel = false;
            }
            LensMode::Floating | LensMode::Collapsed | LensMode::Hidden => {
                self.views_panel = false;
                self.split_canvas = None;
            }
        }
    }

    pub(super) fn view_source_button(&mut self, cx: &mut Context<Self>) -> Option<Button> {
        let spec = self.state.view.clone()?;
        let lines = self.state.note.as_ref()?.markdown.lines().count();
        let model = self.live_model()?;
        let row = source_row(&spec, lines, &model.0)?;
        Some(small_button("view-source", "Go to source").on_click(
            cx.listener(move |this, _, window, cx| this.jump_to_note_row(row, window, cx)),
        ))
    }

    fn render_lens_header(
        &mut self,
        title: String,
        mode: LensMode,
        scenario: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let expand_target = self.last_open_lens;
        let pinned = self.state.view.as_ref().is_some_and(|spec| spec.pinned);
        div()
            .px_3()
            .py_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(title),
            )
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(if scenario {
                        theme::claude_warm()
                    } else {
                        theme::ink_muted()
                    })
                    .child(if scenario { "What if" } else { "Live" }),
            )
            .when_some(self.view_source_button(cx), |row, button| row.child(button))
            .when(scenario, |row| {
                row.child(
                    small_button("commit-preview", "Apply")
                        .tooltip("Apply the preview to this note")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.commit_scenario(window, cx);
                        })),
                )
                .child(
                    small_button("discard-preview", "Discard").on_click(
                        cx.listener(|this, _, window, cx| this.discard_scenario(window, cx)),
                    ),
                )
            })
            .when(!scenario, |row| {
                row.child(
                    small_button("start-preview", "What if")
                        .tooltip("Preview changes without editing the note")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_scenario(window, cx);
                        })),
                )
            })
            .when(mode != LensMode::Embedded, |row| {
                row.child(
                    small_button("embed-live-view", "Embed")
                        .tooltip("Embed this lens inside the note")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_lens_mode(LensMode::Embedded);
                            cx.notify();
                        })),
                )
            })
            .when(mode != LensMode::Floating, |row| {
                row.child(
                    small_button("float-live-view", "Float")
                        .tooltip("Float this lens beside its anchor")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_lens_mode(LensMode::Floating);
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("pin-live-view")
                    .ghost()
                    .xsmall()
                    .compact()
                    .size(px(24.))
                    .selected(pinned)
                    .child(icons::icon_sized(icons::PIN, 15., theme::ink()))
                    .tooltip(if pinned { "Unpin view" } else { "Pin view" })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.cancel_job();
                        if this.flush_editor(cx) {
                            super::report(&mut this.status, this.state.pin(!pinned), "");
                            this.sync_view_block_in_doc();
                            this.commit_block_document(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                small_button("dock-live-view", "Dock")
                    .tooltip("Move this lens to the side panel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_lens_mode(LensMode::Drawer);
                        cx.notify();
                    })),
            )
            .child(
                small_button(
                    "toggle-live-view",
                    if mode == LensMode::Collapsed {
                        "Expand"
                    } else {
                        "Collapse"
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if mode == LensMode::Collapsed {
                        this.set_lens_mode(expand_target);
                    } else {
                        this.set_lens_mode(LensMode::Collapsed);
                    }
                    cx.notify();
                })),
            )
            .child(
                Button::new("hide-live-view")
                    .ghost()
                    .xsmall()
                    .compact()
                    .size(px(24.))
                    .child(icons::icon_sized(icons::EYE, 15., theme::ink()))
                    .tooltip("Hide view")
                    .disabled(scenario)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_lens_mode(LensMode::Hidden);
                        cx.notify();
                    })),
            )
    }

    pub(super) fn render_suggestion_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.state.view.is_some() {
            return None;
        }
        let suggestions = self.collected_suggestions();
        let pinned = self.state.pinned.clone();
        if suggestions.is_empty() && pinned.is_empty() {
            return None;
        }
        let chip = theme::chip_button(false, cx);
        let pinned_chip = theme::chip_button(true, cx);
        Some(
            div()
                .id("canvas-suggestion-strip")
                .flex_shrink_0()
                .mx_4()
                .my_2()
                .px_3()
                .py_2()
                .rounded(px(theme::RADIUS_LG))
                .border_1()
                .border_color(theme::border_subtle())
                .bg(theme::surface_subtle())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pr_1()
                        .text_xs()
                        .font_medium()
                        .text_color(theme::ink_muted())
                        .child(icons::icon_sized(
                            icons::SPARKLES,
                            12.5,
                            theme::claude_warm(),
                        ))
                        .child("Live lenses"),
                )
                .children(pinned.into_iter().map(|spec| {
                    let id = spec.id;
                    Button::new(SharedString::from(format!("canvas-pinned-{}", id.0)))
                        .label(spec.label)
                        .custom(pinned_chip)
                        .shadow(theme::shadow_chip())
                        .rounded(px(theme::RADIUS_MD))
                        .xsmall()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.cancel_job();
                            if super::report(&mut this.status, this.state.show_pinned(id), "")
                                .is_some()
                            {
                                this.activate_view_ui();
                            }
                            this.schedule_drift(window, cx);
                            cx.notify();
                        }))
                }))
                .children(suggestions.into_iter().map(|suggestion| {
                    let id = SharedString::from(format!("canvas-sugg-{}", suggestion.id));
                    let mut button = Button::new(id)
                        .label(suggestion.label)
                        .custom(chip)
                        .shadow(theme::shadow_chip())
                        .rounded(px(theme::RADIUS_MD))
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_job();
                            if super::report(
                                &mut this.status,
                                this.state.install(suggestion.view.clone()),
                                "",
                            )
                            .is_some()
                            {
                                this.activate_view_ui();
                            }
                            cx.notify();
                        }));
                    if !suggestion.description.trim().is_empty() {
                        button = button.tooltip(suggestion.description);
                    }
                    button
                }))
                .child(
                    Button::new("canvas-ask-dendrite")
                        .label("Ask…")
                        .ghost()
                        .xsmall()
                        .compact()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.views_panel = true;
                            this.annotations_dirty = true;
                            this.ask.update(cx, |input, cx| input.focus(window, cx));
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_embedded_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mode = self.effective_lens_mode()?;
        match mode {
            LensMode::Drawer | LensMode::Floating => return None,
            LensMode::Hidden => {
                let title = self.state.view.as_ref()?.label.clone();
                let target = self.last_open_lens;
                return Some(
                    div()
                        .flex_shrink_0()
                        .px_5()
                        .py_1()
                        .child(
                            small_button("restore-live-view", "Show view")
                                .tooltip(title)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_lens_mode(target);
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
            }
            LensMode::Collapsed => return self.render_collapsed_view(window, cx),
            LensMode::Embedded => {}
        }

        let title = self.state.view.as_ref()?.label.clone();
        let scenario = self.is_scenario();
        let mut card = div()
            .id("live-view")
            .flex_shrink_0()
            .mx_4()
            .my_2()
            .border_1()
            .border_l_2()
            .border_color(if scenario {
                theme::claude_warm().opacity(0.55)
            } else {
                theme::border_card()
            })
            .rounded(px(theme::RADIUS_LG))
            .bg(theme::surface_subtle())
            .shadow(theme::shadow_chip())
            .child(self.render_lens_header(title, LensMode::Embedded, scenario, cx))
            .when_some(self.scenario_summary(), |card, changes| card.child(changes));

        match self.live_evaluated() {
            Err(error) => {
                self.controls.clear();
                card = card.child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_xs()
                        .text_color(theme::danger())
                        .child(format!("Cannot evaluate view: {error}")),
                );
            }
            Ok(view) => {
                card = card.child(
                    div()
                        .id("live-view-content")
                        .w_full()
                        .max_h(window.viewport_size().height * 0.38)
                        .overflow_y_scroll()
                        .px_3()
                        .pb_2p5()
                        .child(self.primitive(view, "root", window, cx)),
                );
            }
        }
        Some(card.into_any_element())
    }

    pub(super) fn render_collapsed_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let title = self.state.view.as_ref()?.label.clone();
        let scenario = self.is_scenario();
        let summary_text = match self.live_evaluated() {
            Ok(view) => derived::inline_summary(&view),
            Err(error) => Some(format!("Error: {error}")),
        };
        let mut strip = div()
            .id("live-view-collapsed")
            .flex_shrink_0()
            .mx_4()
            .my_1()
            .border_1()
            .border_l_2()
            .border_color(theme::tint_warm_border())
            .rounded(px(theme::RADIUS_MD))
            .bg(theme::surface_subtle())
            .child(self.render_lens_header(title, LensMode::Collapsed, scenario, cx))
            .when_some(self.scenario_summary(), |card, changes| card.child(changes));
        if let Some(summary) = summary_text {
            strip = strip.child(
                div()
                    .px_3()
                    .pb_1p5()
                    .text_xs()
                    .text_color(theme::ink_secondary())
                    .truncate()
                    .child(summary),
            );
        }
        Some(strip.into_any_element())
    }

    pub(super) fn render_floating_view(
        &mut self,
        editor_width: Pixels,
        anchor_pos: (Pixels, Pixels, Pixels),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.effective_lens_mode() != Some(LensMode::Floating) {
            return None;
        }
        let title = self.state.view.as_ref()?.label.clone();
        let scenario = self.is_scenario();
        let (anchor_x, anchor_top, anchor_height) = anchor_pos;
        let pop_w = px(380.);
        let max_left = (editor_width - pop_w - px(16.)).max(px(EDITOR_PAD_X));
        let left = anchor_x.clamp(px(EDITOR_PAD_X), max_left);
        let below_top = anchor_top + anchor_height + px(8.);
        let avail_h = window.viewport_size().height - px(theme::TOP_BAR_HEIGHT + 24.);
        let top = if below_top + px(300.) > avail_h && anchor_top > px(240.) {
            (anchor_top - px(260.)).max(px(EDITOR_PAD_Y))
        } else {
            below_top
        };

        let mut popover = div()
            .id("floating-live-view")
            .absolute()
            .left(left)
            .top(top)
            .w(pop_w.min((editor_width - px(24.)).max(px(220.))))
            .max_h(px(340.))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(if scenario {
                theme::claude_warm().opacity(0.6)
            } else {
                theme::border_card()
            })
            .rounded(px(theme::RADIUS_LG))
            .shadow(theme::shadow_popover())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_lens_header(title, LensMode::Floating, scenario, cx))
            .when_some(self.scenario_summary(), |card, changes| card.child(changes));

        match self.live_evaluated() {
            Err(error) => {
                self.controls.clear();
                popover = popover.child(
                    div()
                        .px_3()
                        .pb_2p5()
                        .text_xs()
                        .text_color(theme::danger())
                        .child(format!("Cannot evaluate view: {error}")),
                );
            }
            Ok(view) => {
                popover = popover.child(
                    div()
                        .id("floating-live-view-content")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px_3()
                        .pb_2p5()
                        .child(self.primitive(view, "root", window, cx)),
                );
            }
        }
        Some(popover.into_any_element())
    }

    pub(super) fn scenario_summary(&mut self) -> Option<AnyElement> {
        if !self.is_scenario() {
            return None;
        }
        let mut applied = self
            .what_if_diffs()
            .iter()
            .map(live::WhatIfDiff::summary)
            .collect::<Vec<_>>();
        applied.extend(self.scenario_control_changes());
        let mut metrics = Vec::new();
        if !applied.is_empty()
            && let Some(note) = &self.state.note
            && let Ok(before) =
                self.state
                    .evaluated_with_bindings(&note.markdown, Default::default(), None)
            && let Ok(after) = self.live_evaluated()
        {
            metric_changes(&before, &after, &mut metrics);
        }
        Some(
            div()
                .id("what-if-changes")
                .px_3()
                .pb_2()
                .max_h(px(112.))
                .overflow_y_scroll()
                .text_xs()
                .text_color(theme::ink_secondary())
                .child(if applied.is_empty() {
                    "No changes to apply"
                } else {
                    "Will apply"
                })
                .children(applied.into_iter().map(|change| div().child(change)))
                .when(!metrics.is_empty(), |body| {
                    body.child(div().mt_1().child("Result preview"))
                })
                .children(metrics.into_iter().map(|change| div().child(change)))
                .into_any_element(),
        )
    }

    fn finish_exact_number(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.exact_number.take() else {
            return;
        };
        if apply {
            let Some(value) = exact_number(edit.field.read(cx).value().as_ref()) else {
                self.exact_number = Some(edit);
                self.status = "Enter a finite number without grouping separators.".into();
                cx.notify();
                return;
            };
            self.status = "".into();
            self.change_binding_number(edit.key, value, window, cx);
        }
        edit.return_to
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn exact_number_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.exact_number.as_ref()?;
        Some(
            div()
                .id("exact-number-prompt")
                .mx_4()
                .mb_1()
                .p_2()
                .bg(theme::surface_subtle())
                .rounded(px(theme::RADIUS_MD))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "escape") {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.finish_exact_number(event.keystroke.key == "enter", window, cx);
                    }
                }))
                .child(div().text_sm().child(edit.label.clone()))
                .child(div().w(px(112.)).child(Input::new(&edit.field).small()))
                .child(small_button("apply-exact-number", "Set value").on_click(
                    cx.listener(|this, _, window, cx| this.finish_exact_number(true, window, cx)),
                ))
                .child(small_button("cancel-exact-number", "Cancel").on_click(
                    cx.listener(|this, _, window, cx| this.finish_exact_number(false, window, cx)),
                ))
                .into_any_element(),
        )
    }

    pub(super) fn render_numeric_overlay_for_input(
        &mut self,
        target_input: &InputEntity,
        line_offset: usize,
        editor_width: Pixels,
        annotations: &[PositionedAnnotation],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.links.is_some()
            || self.inspected_annotation.is_some()
            || self.exact_number.is_some()
        {
            return None;
        }

        let input = target_input.read(cx);
        if !input.focus_handle(cx).is_focused(window) {
            return None;
        }
        let rope = input.text();
        let caret = input.cursor();
        let local_row = rope.offset_to_point(caret).row;
        let global_row = local_row + line_offset;
        let line_start_local = rope.line_start_offset(local_row);
        let line_end_local = rope.line_start_offset(local_row + 1);
        let line_str = rope.slice(line_start_local..line_end_local).to_string();

        let binding = self
            .live_bindings()
            .iter()
            .find(|binding| binding.line == global_row)?
            .clone();

        // Compute the token end inside this segment's rope by matching the token slice.
        let full_md = self.state.note.as_ref()?.markdown.as_str();
        let token_str = full_md.get(binding.range.clone())?;
        let raw_line_start = full_md[..binding.range.start]
            .rfind('\n')
            .map_or(0, |pos| pos + 1);
        let col_end_bytes = binding.range.end - raw_line_start;
        if col_end_bytes > line_str.len() {
            return None;
        }
        let local_end_byte = line_start_local + col_end_bytes;
        let (left, top) = target_input.update(cx, |input, cx| {
            let rope = input.text();
            let anchor = rope.offset_to_offset_utf16(local_end_byte);
            let caret_u16 = rope.offset_to_offset_utf16(caret);
            let origin = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
            let end = input.bounds_for_range(anchor..anchor, Bounds::default(), window, cx)?;
            let cursor =
                input.bounds_for_range(caret_u16..caret_u16, Bounds::default(), window, cx)?;
            if end.origin.x <= px(0.) || end.origin.y != cursor.origin.y {
                return None;
            }
            let top = px(EDITOR_PAD_Y) + end.origin.y - origin.origin.y;
            let mut left = px(EDITOR_PAD_X + 8.) + end.origin.x;
            for pill in annotations.iter().filter(|pill| pill.top == top) {
                left = left.max(pill.left + px(20. + 7.5 * pill.label.chars().count() as f32));
            }
            (top >= px(EDITOR_PAD_Y) && left + px(60.) < editor_width).then_some((left, top))
        })?;

        let value = self.live_number(&binding.key, binding.value);
        let step = bindings::smart_step(value, binding.format);
        let step_label = format_step_label(step, binding.format);
        let token_owned = token_str.to_owned();
        let refocus = target_input.clone();
        let return_to = refocus.clone();
        let key = binding.key.clone();
        let label = binding.label.clone();
        let step_tip = format!("Set an exact value · Step {step_label}");

        Some(
            div()
                .id(("numeric-line-adjustments", global_row))
                .absolute()
                .left(left)
                .top(top)
                .flex()
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children([(-step, "−", "decrease"), (step, "+", "increase")].map(
                    |(delta, symbol, id)| {
                        let label = binding.label.clone();
                        let key = binding.key.clone();
                        let source_token = token_owned.clone();
                        let tip = format!("{id} {label} by {step_label}");
                        let focus_target = refocus.clone();
                        small_button(id, symbol)
                            .size(px(22.))
                            .px_0()
                            .tooltip(tip)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let binding = this
                                    .live_bindings()
                                    .iter()
                                    .find(|item| item.key == key)
                                    .cloned();
                                if let Some(binding) = binding {
                                    let current = this.live_number(&key, binding.value);
                                    if let Some(next) =
                                        live::step_number(current, delta, &source_token)
                                    {
                                        this.change_binding_number(key.clone(), next, window, cx);
                                    }
                                }
                                focus_target.update(cx, |input, cx| input.focus(window, cx));
                            }))
                    },
                ))
                .when(left + px(100.) < editor_width, |row| {
                    row.child(
                        small_button("edit-exact-number", "Edit")
                            .tooltip(step_tip)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let field = super::field("Number", window, cx);
                                field.update(cx, |input, cx| {
                                    input.set_value(value.to_string(), window, cx);
                                    input.focus(window, cx);
                                });
                                this.exact_number = Some(ExactNumberEdit {
                                    key: key.clone(),
                                    label: format!("{label} · Step {step_label}"),
                                    field,
                                    return_to: return_to.clone(),
                                });
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn render_what_if_diff_pills(
        &mut self,
        target_input: &InputEntity,
        line_offset: usize,
        has_numeric_overlay: bool,
        annotations: &[PositionedAnnotation],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let input = target_input.read(cx);
        let rope = input.text();
        let line_count = rope.offset_to_point(rope.len()).row + 1;
        let active =
            has_numeric_overlay.then(|| rope.offset_to_point(input.cursor()).row + line_offset);
        let diffs: Vec<live::WhatIfDiff> = self
            .what_if_diffs()
            .into_iter()
            .filter(|diff| {
                diff.line >= line_offset
                    && diff.line < line_offset + line_count
                    && Some(diff.line) != active
            })
            .collect();
        if diffs.is_empty() {
            return None;
        }
        let pills: Vec<(Pixels, Pixels, String)> = target_input
            .update(cx, |input, cx| {
                let origin = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
                let utf16_targets: Vec<(usize, String)> = {
                    let rope = input.text();
                    diffs
                        .into_iter()
                        .map(|diff| {
                            let local_line = diff.line - line_offset;
                            let line_start = rope.line_start_offset(local_line);
                            let next_start = rope.line_start_offset(local_line + 1);
                            let trimmed_end = rope
                                .slice(line_start..next_start)
                                .to_string()
                                .trim_end_matches(['\r', '\n'])
                                .len();
                            let utf16 = rope.offset_to_offset_utf16(line_start + trimmed_end);
                            (utf16, format!("{} → {}", diff.old_token, diff.new_token))
                        })
                        .collect()
                };
                Some(
                    utf16_targets
                        .into_iter()
                        .filter_map(|(utf16, label)| {
                            let bounds = input.bounds_for_range(
                                utf16..utf16,
                                Bounds::default(),
                                window,
                                cx,
                            )?;
                            if bounds.origin.x <= px(0.) {
                                return None;
                            }
                            let top = px(EDITOR_PAD_Y) + bounds.origin.y - origin.origin.y;
                            let mut left = px(EDITOR_PAD_X + 10.) + bounds.origin.x;
                            for pill in annotations.iter().filter(|pill| pill.top == top) {
                                left = left.max(
                                    pill.left + px(20. + 7.5 * pill.label.chars().count() as f32),
                                );
                            }
                            Some((left, top, label))
                        })
                        .collect(),
                )
            })
            .unwrap_or_default();
        if pills.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .children(
                    pills
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (left, top, label))| {
                            div()
                                .id(("what-if-diff-pill", idx))
                                .absolute()
                                .left(left)
                                .top(top)
                                .h(px(19.))
                                .px(px(6.))
                                .rounded(px(theme::RADIUS_SM))
                                .bg(theme::tint_warm())
                                .border_1()
                                .border_color(theme::claude_warm().opacity(0.4))
                                .flex()
                                .items_center()
                                .text_size(px(11.))
                                .font_medium()
                                .text_color(theme::claude_warm())
                                .whitespace_nowrap()
                                .child(label)
                        }),
                )
                .into_any_element(),
        )
    }
}

fn small_button(id: &'static str, label: &'static str) -> Button {
    Button::new(id).label(label).ghost().xsmall().compact()
}

#[cfg(test)]
mod tests {
    use notes_domain::{ChartKind, Expr, LayoutDirection, NoteId, ViewPrimitive, ViewSpecId};

    use super::*;

    #[test]
    fn exact_values_accept_decimal_separators_and_reject_ambiguous_input() {
        assert_eq!(exact_number("12.5"), Some(12.5));
        assert_eq!(exact_number(" -12,5 "), Some(-12.5));
        assert_eq!(exact_number("1,234.5"), None);
        assert_eq!(exact_number("NaN"), None);
        assert_eq!(exact_number("1e4"), None);
    }

    #[test]
    fn contextual_placement_keeps_simulators_embedded_and_dense_views_in_drawer() {
        let compact = ViewPrimitive::Stack {
            direction: LayoutDirection::Vertical,
            children: vec![
                ViewPrimitive::Metric {
                    label: "Total".into(),
                    value: Expr::Number(42.0),
                    unit: None,
                },
                ViewPrimitive::Slider {
                    id: "rate".into(),
                    label: "Rate".into(),
                    min: 0.0,
                    max: 100.0,
                    step: 1.0,
                    default_value: 10.0,
                    bind: None,
                },
            ],
        };
        assert_eq!(default_lens_mode(&compact), LensMode::Embedded);

        let pizza_6_leaves = ViewPrimitive::Stack {
            direction: LayoutDirection::Vertical,
            children: (0..6)
                .map(|i| ViewPrimitive::Metric {
                    label: format!("M{i}"),
                    value: Expr::Number(i as f64),
                    unit: None,
                })
                .collect(),
        };
        assert_eq!(default_lens_mode(&pizza_6_leaves), LensMode::Embedded);

        let chart = ViewPrimitive::SimpleChart {
            kind: ChartKind::Bar,
            title: "Spend".into(),
            x_field: "name".into(),
            y_field: "amount".into(),
            data: Expr::Var("items".into()),
        };
        assert_eq!(default_lens_mode(&chart), LensMode::Drawer);
    }

    #[test]
    fn anchor_resolution_prefers_explicit_then_bound_inputs_then_last_non_empty_line() {
        let md = "Tengo $30 millones.\n\nGastos:\n- Arriendo: $820.000\n- Transporte: $200.000\n\n¿Cuánto duro?\n";
        let model = bindings::parse_document(md);
        let spec = ViewSpec {
            id: ViewSpecId::from_u128(1),
            source_note: NoteId::from_u128(2),
            label: "Runway".into(),
            pinned: false,
            referenced_notes: vec![],
            extraction_rules: vec![],
            drift_signature: String::new(),
            anchor_line: None,
            anchor_block: None,
            primitive: ViewPrimitive::Slider {
                id: "arriendo".into(),
                label: "Arriendo".into(),
                min: 0.0,
                max: 2_000_000.0,
                step: 10_000.0,
                default_value: 820_000.0,
                bind: Some(SourceBinding::Key("arriendo".into())),
            },
            controls_state: Default::default(),
        };
        assert_eq!(resolve_anchor_line(&spec, md, &model), 3);

        let mut explicit = spec;
        explicit.anchor_line = Some(4);
        assert_eq!(resolve_anchor_line(&explicit, md, &model), 4);
    }
}
