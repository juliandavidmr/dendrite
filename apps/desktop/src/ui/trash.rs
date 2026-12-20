//! Trash overlay (Notion's Trash / Obsidian's .trash): restore notes in place or delete them
//! permanently.

use gpui::{Context, MouseButton, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};
use notes_i18n::t;

use super::{Editor, report, theme};

impl Editor {
    pub(super) fn render_trash(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.trash_open {
            return None;
        }
        let notes = match self.state.trashed_notes() {
            Ok(notes) => notes,
            Err(error) => {
                self.status.set_error(super::error_text::localize(&*error));
                Vec::new()
            }
        };
        let empty = notes.is_empty();
        let rows = notes.into_iter().map(|note| {
            let id = note.id;
            div()
                .id(gpui::ElementId::Name(format!("trash-{}", id.0).into()))
                .h(px(38.))
                .px_3()
                .mx_1p5()
                .rounded(px(theme::RADIUS_SM))
                .flex()
                .items_center()
                .gap_2()
                .hover(|row| row.bg(theme::sidebar_hover()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(theme::TEXT_UI))
                        .text_color(theme::ink())
                        .child(crate::app_state::display_title(&note.title)),
                )
                .child(
                    Button::new(gpui::ElementId::Name(format!("restore-{}", id.0).into()))
                        .label(t!("trash.restore"))
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if report(&mut this.status, this.state.restore_note(id), "").is_some() {
                                this.status.set_info(t!("trash.restored"));
                                this.navigate_to(id, true, window, cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(gpui::ElementId::Name(format!("purge-{}", id.0).into()))
                        .label(t!("trash.delete_forever"))
                        .ghost()
                        .xsmall()
                        .text_color(theme::danger())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if report(&mut this.status, this.state.purge_note(id), "").is_some() {
                                this.status.set_info(t!("trash.deleted_permanently"));
                            }
                            cx.notify();
                        })),
                )
        });
        Some(
            div()
                .id("trash-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(0.18))
                .flex()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.trash_open = false;
                        this.refocus_editor(window, cx);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("trash")
                        .mt(px(96.))
                        .w(px(520.))
                        .max_h(px(480.))
                        .flex()
                        .flex_col()
                        .rounded(px(theme::RADIUS_LG))
                        .bg(theme::surface_elevated())
                        .border_1()
                        .border_color(theme::border_card())
                        .shadow(theme::shadow_popover())
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px_4()
                                .py_3()
                                .border_b_1()
                                .border_color(theme::border_subtle())
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(theme::TEXT_UI))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(theme::ink())
                                        .child(t!("trash.title")),
                                )
                                .child(
                                    Button::new("trash-close")
                                        .label(t!("trash.done"))
                                        .ghost()
                                        .xsmall()
                                        .on_click(cx.listener(
                                            |this, _, window: &mut Window, cx| {
                                                this.trash_open = false;
                                                this.refocus_editor(window, cx);
                                                cx.notify();
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .id("trash-rows")
                                .py_1p5()
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .children(rows)
                                .when(empty, |list| {
                                    list.child(
                                        div()
                                            .px_4()
                                            .py_6()
                                            .text_center()
                                            .text_size(px(theme::TEXT_UI_SMALL))
                                            .text_color(theme::ink_muted())
                                            .child(t!("trash.empty")),
                                    )
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}
