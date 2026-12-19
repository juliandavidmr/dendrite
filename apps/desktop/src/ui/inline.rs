use gpui::{
    AnyElement, Bounds, Context, EntityInputHandler, MouseButton, Pixels, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable, RopeExt, Sizable, StyledExt,
    button::{Button, ButtonVariants},
};

use super::{EDITOR_PAD_X, EDITOR_PAD_Y, Editor, PositionedAnnotation, derived, theme};

impl Editor {
    pub(super) fn render_inline_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let title = self.state.view.as_ref()?.label.clone();
        if self.hidden_view {
            return Some(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_1()
                    .child(
                        small_button("restore-live-view", "Show view")
                            .tooltip(title)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hidden_view = false;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }

        let scenario = self.is_scenario();
        let mut card =
            div()
                .id("live-view")
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme::border_subtle())
                .bg(theme::surface_subtle())
                .child(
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
                                .child(if scenario { "What if preview" } else { "Live" }),
                        )
                        .when(scenario, |row| {
                            row.child(
                                small_button("commit-preview", "Commit")
                                    .tooltip("Apply the preview to this note")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit_scenario(window, cx);
                                    })),
                            )
                            .child(
                                small_button("discard-preview", "Discard").on_click(cx.listener(
                                    |this, _, window, cx| this.discard_scenario(window, cx),
                                )),
                            )
                        })
                        .when(!scenario, |row| {
                            row.child(
                                small_button("start-preview", "What if")
                                    .tooltip("Preview numeric changes without editing the note")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_scenario(window, cx);
                                    })),
                            )
                        })
                        .child(
                            small_button(
                                "toggle-live-view",
                                if self.collapsed { "Expand" } else { "Collapse" },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.collapsed = !this.collapsed;
                                if this.collapsed {
                                    this.controls.clear();
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            small_button("hide-live-view", "Hide")
                                .disabled(scenario)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.hidden_view = true;
                                    this.controls.clear();
                                    cx.notify();
                                })),
                        ),
                );

        let evaluated = self.live_evaluated();
        match (self.collapsed, evaluated) {
            (_, Err(error)) => {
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
            (true, Ok(view)) => {
                if let Some(summary) = derived::inline_summary(&view) {
                    card = card.child(
                        div()
                            .px_3()
                            .pb_2()
                            .text_xs()
                            .text_color(theme::ink_secondary())
                            .truncate()
                            .child(summary),
                    );
                }
            }
            (false, Ok(view)) => {
                card = card.child(
                    div()
                        .id("live-view-content")
                        .w_full()
                        .max_h(window.viewport_size().height * 0.3)
                        .overflow_y_scroll()
                        .px_3()
                        .pb_2()
                        .child(self.primitive(view, "root", window, cx)),
                );
            }
        }
        Some(card.into_any_element())
    }

    pub(super) fn render_numeric_overlay(
        &mut self,
        editor_width: Pixels,
        annotations: &[PositionedAnnotation],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let input = self.input.read(cx);
        if self.links.is_some() || self.inspected_annotation.is_some() {
            return None;
        }

        let rope = input.text();
        let caret = input.cursor();
        let row = rope.offset_to_point(caret).row;
        let line_start = rope.line_start_offset(row);
        let line_end = rope.line_start_offset(row + 1);
        let bindings = self.live_bindings();
        let binding = bindings
            .get(bindings.partition_point(|binding| binding.range.start < line_start))
            .filter(|binding| binding.range.end <= line_end)?
            .clone();
        let (left, top) = self.input.update(cx, |input, cx| {
            let rope = input.text();
            let anchor = rope.offset_to_offset_utf16(binding.range.end);
            let caret = rope.offset_to_offset_utf16(caret);
            let origin = input.bounds_for_range(0..0, Bounds::default(), window, cx)?;
            let end = input.bounds_for_range(anchor..anchor, Bounds::default(), window, cx)?;
            let cursor = input.bounds_for_range(caret..caret, Bounds::default(), window, cx)?;
            if end.origin.x <= px(0.) || end.origin.y != cursor.origin.y {
                return None;
            }
            let top = px(EDITOR_PAD_Y) + end.origin.y - origin.origin.y;
            let mut left = px(EDITOR_PAD_X + 8.) + end.origin.x;
            for pill in annotations.iter().filter(|pill| pill.top == top) {
                // Leave room even for wide glyphs in the 11px annotation label.
                left = left.max(pill.left + px(20. + 14. * pill.label.chars().count() as f32));
            }
            (top >= px(EDITOR_PAD_Y) && left + px(60.) < editor_width).then_some((left, top))
        })?;

        Some(
            div()
                .id("numeric-line-adjustments")
                .absolute()
                .left(left)
                .top(top)
                .flex()
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children([(-1.0, "−", "decrease"), (1.0, "+", "increase")].map(
                    |(delta, symbol, id)| {
                        let label = binding.label.clone();
                        let key = binding.key.clone();
                        small_button(id, symbol)
                            .size(px(22.))
                            .px_0()
                            .tooltip(format!("{id} {label} by 1"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(binding) =
                                    this.live_bindings().iter().find(|item| item.key == key)
                                {
                                    let committed = binding.value;
                                    let value = this.live_number(&key, committed);
                                    this.change_number(
                                        None,
                                        key.clone(),
                                        value + delta,
                                        window,
                                        cx,
                                    );
                                }
                                this.input.update(cx, |input, cx| input.focus(window, cx));
                            }))
                    },
                ))
                .into_any_element(),
        )
    }
}

fn small_button(id: &'static str, label: &'static str) -> Button {
    Button::new(id).label(label).ghost().xsmall().compact()
}
