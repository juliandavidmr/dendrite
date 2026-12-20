use gpui::{AnyElement, Context, MouseButton, Pixels, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    Selectable, Sizable, StyledExt,
    button::{Button, ButtonVariants},
};

use notes_domain::{ExtractionRule, SourceBinding, ViewPrimitive, ViewSpec};
use notes_i18n::t;

use super::{EDITOR_PAD_X, EDITOR_PAD_Y, Editor, derived, icons, lens_origin::StripLens, theme};
use crate::bindings::DocumentModel;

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
            }
            LensMode::Embedded => {
                self.views_panel = false;
            }
            LensMode::Floating | LensMode::Collapsed | LensMode::Hidden => {
                self.views_panel = false;
            }
        }
    }

    pub(super) fn view_source_button(&mut self, cx: &mut Context<Self>) -> Option<Button> {
        let spec = self.state.view.clone()?;
        let lines = self.state.note.as_ref()?.markdown.lines().count();
        let model = self.live_model()?;
        let row = source_row(&spec, lines, &model.0)?;
        Some(
            lens_icon_button(
                "view-source",
                icons::LOCATE,
                t!("views.go_to_source_tooltip"),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.jump_to_note_row(row, window, cx)),
            ),
        )
    }

    fn render_lens_header(
        &mut self,
        title: String,
        mode: LensMode,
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
                    .text_color(theme::ink_muted())
                    .child(t!("views.live")),
            )
            .when_some(self.view_source_button(cx), |row, button| row.child(button))
            .when(mode != LensMode::Embedded, |row| {
                row.child(
                    lens_icon_button(
                        "embed-live-view",
                        icons::EMBED_BLOCK,
                        t!("views.embed_tooltip"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_lens_mode(LensMode::Embedded);
                        cx.notify();
                    })),
                )
            })
            .when(mode != LensMode::Floating, |row| {
                row.child(
                    lens_icon_button(
                        "float-live-view",
                        icons::PICTURE_IN_PICTURE,
                        t!("views.float_tooltip"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_lens_mode(LensMode::Floating);
                        cx.notify();
                    })),
                )
            })
            .child(
                lens_icon_button(
                    "pin-live-view",
                    icons::PIN,
                    if pinned {
                        t!("views.unpin_view")
                    } else {
                        t!("views.pin_view")
                    },
                )
                .selected(pinned)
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
                lens_icon_button(
                    "dock-live-view",
                    icons::PANEL_RIGHT,
                    t!("views.dock_tooltip"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_lens_mode(LensMode::Drawer);
                    cx.notify();
                })),
            )
            .child(
                if mode == LensMode::Collapsed {
                    lens_icon_button(
                        "toggle-live-view",
                        icons::CHEVRONS_UP_DOWN,
                        t!("views.expand_tooltip"),
                    )
                } else {
                    lens_icon_button(
                        "toggle-live-view",
                        icons::CHEVRONS_DOWN_UP,
                        t!("views.collapse_tooltip"),
                    )
                }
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
                lens_icon_button("hide-live-view", icons::EYE_OFF, t!("views.hide_view")).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.set_lens_mode(LensMode::Hidden);
                        cx.notify();
                    }),
                ),
            )
    }

    pub(super) fn render_suggestion_strip(
        &mut self,
        suggestions: Vec<StripLens>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.state.view.is_some() {
            return None;
        }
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
                .mx(px(self.content_pad_x))
                .my_2()
                .px_3()
                .py_2()
                .rounded(px(theme::RADIUS_LG))
                .border_1()
                .border_color(theme::border_subtle())
                .bg(theme::surface_subtle())
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.lens_strip_hovered = *hovered;
                    if !*hovered {
                        this.hovered_lens = None;
                    }
                    cx.notify();
                }))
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
                        .child(t!("views.live_lenses")),
                )
                .children(pinned.into_iter().map(|spec| {
                    let id = spec.id;
                    Button::new(SharedString::from(format!("canvas-pinned-{}", id.0)))
                        .label(spec.label)
                        .custom(pinned_chip)
                        .shadow(theme::shadow_chip())
                        .rounded(px(theme::RADIUS_MD))
                        .xsmall()
                        .cursor_pointer()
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
                .children(suggestions.into_iter().map(|lens| {
                    let suggestion = lens.suggestion.clone();
                    let id = SharedString::from(format!("canvas-sugg-{}", suggestion.id));
                    let label = div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when_some(lens.tone, |label, tone| {
                            label
                                .child(div().size(px(6.)).rounded_full().bg(theme::lens_tone(tone)))
                        })
                        .child(suggestion.label.clone());
                    let mut button = Button::new(id)
                        .child(label)
                        .custom(chip)
                        .shadow(theme::shadow_chip())
                        .rounded(px(theme::RADIUS_MD))
                        .xsmall()
                        .cursor_pointer()
                        .when(lens.tone.is_some(), |button| {
                            button.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                this.hover_strip_lens(&lens, *hovered);
                                cx.notify();
                            }))
                        })
                        .on_click({
                            let suggestion = suggestion.clone();
                            cx.listener(move |this, _, _, cx| {
                                this.install_suggestion(&suggestion);
                                cx.notify();
                            })
                        });
                    if !suggestion.description.trim().is_empty() {
                        button = button.tooltip(suggestion.description.clone());
                    }
                    button
                }))
                .child(
                    Button::new("canvas-ask-dendrite")
                        .label(t!("views.ask"))
                        .ghost()
                        .xsmall()
                        .compact()
                        .cursor_pointer()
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
                            Button::new("restore-live-view")
                                .ghost()
                                .xsmall()
                                .compact()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(icons::icon_sized(icons::EYE, 14., theme::ink()))
                                        .child(title),
                                )
                                .tooltip(t!("views.show_view"))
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
        let mut card = div()
            .id("live-view")
            .flex_shrink_0()
            .mx_4()
            .my_2()
            .border_1()
            .border_l_2()
            .border_color(theme::border_card())
            .rounded(px(theme::RADIUS_LG))
            .bg(theme::surface_subtle())
            .shadow(theme::shadow_chip())
            .child(self.render_lens_header(title, LensMode::Embedded, cx));

        match self.live_evaluated() {
            Err(error) => {
                self.controls.clear();
                card = card.child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_xs()
                        .text_color(theme::danger())
                        .child(t!("views.cannot_evaluate", error = error)),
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
        let summary_text = match self.live_evaluated() {
            Ok(view) => derived::inline_summary(&view),
            Err(error) => Some(t!("views.error", error = error)),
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
            .child(self.render_lens_header(title, LensMode::Collapsed, cx));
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
            .border_color(theme::border_card())
            .rounded(px(theme::RADIUS_LG))
            .shadow(theme::shadow_popover())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_lens_header(title, LensMode::Floating, cx));

        match self.live_evaluated() {
            Err(error) => {
                self.controls.clear();
                popover = popover.child(
                    div()
                        .px_3()
                        .pb_2p5()
                        .text_xs()
                        .text_color(theme::danger())
                        .child(t!("views.cannot_evaluate", error = error)),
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
}

/// Compact icon-only button used across the Live lens chrome; the tooltip carries
/// the action's name since there is no visible label.
pub(super) fn lens_icon_button(id: &'static str, icon: &'static str, tooltip: String) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .size(px(24.))
        .cursor_pointer()
        .child(icons::icon_sized(icon, 15., theme::ink()))
        .tooltip(tooltip)
}

#[cfg(test)]
mod tests {
    use notes_domain::{ChartKind, Expr, LayoutDirection, ViewPrimitive};

    use super::*;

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
}
