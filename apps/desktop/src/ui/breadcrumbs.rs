//! Header navigation: back/forward arrows and a clickable breadcrumb (Notion's page path).

use gpui::{Context, MouseButton, SharedString, div, prelude::*, px};

use super::{Editor, theme, theme::SingleLine as _};
use crate::app_state::Crumb;

impl Editor {
    pub(super) fn render_breadcrumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let crumbs = self
            .state
            .note
            .as_ref()
            .map(|note| self.state.breadcrumbs(note.id))
            .unwrap_or_default();
        let last = crumbs.len().saturating_sub(1);
        let arrow = |id: &'static str, glyph: &'static str, enabled: bool| {
            div()
                .id(id)
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme::RADIUS_SM))
                .text_size(px(15.))
                .text_color(if enabled {
                    theme::ink_secondary()
                } else {
                    theme::ink_subtle().opacity(0.5)
                })
                .when(enabled, |el| {
                    el.cursor_pointer().hover(|s| s.bg(theme::sidebar_hover()))
                })
                .child(glyph)
        };
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_0p5()
            .child(
                arrow("nav-back", "‹", self.nav.can_go_back()).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.go_back(window, cx)),
                ),
            )
            .child(
                arrow("nav-forward", "›", self.nav.can_go_forward()).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
                ),
            )
            .child(
                div()
                    .ml_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .children(
                        crumbs
                            .into_iter()
                            .enumerate()
                            .map(|(index, (crumb, label))| {
                                let label: SharedString = if label.trim().is_empty() {
                                    "Untitled".into()
                                } else {
                                    label.into()
                                };
                                let current = index == last;
                                div()
                                    .flex()
                                    .items_center()
                                    .min_w_0()
                                    .when(index > 0, |el| {
                                        el.child(
                                            div()
                                                .px_0p5()
                                                .text_size(px(theme::TEXT_UI_SMALL))
                                                .text_color(theme::ink_subtle())
                                                .child("/"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(("crumb", index))
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded(px(theme::RADIUS_SM))
                                            .min_w_0()
                                            .max_w(px(220.))
                                            .single_line()
                                            .text_size(px(theme::TEXT_UI_SMALL))
                                            .text_color(if current {
                                                theme::ink()
                                            } else {
                                                theme::ink_muted()
                                            })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(theme::sidebar_hover()))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                match crumb {
                                                    Crumb::Note(id) => {
                                                        this.navigate_to(id, true, window, cx);
                                                    }
                                                    Crumb::Folder(id) => {
                                                        this.sidebar = true;
                                                        this.expanded_folders.insert(id);
                                                        cx.notify();
                                                    }
                                                }
                                            }))
                                            .child(label),
                                    )
                            }),
                    ),
            )
    }
}

impl Editor {
    /// "Linked mentions" footer (Obsidian's backlinks pane, Notion's backlinks list).
    pub(super) fn render_backlinks(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let note_id = self.state.note.as_ref()?.id;
        let backlinks = self.state.backlinks(note_id);
        if backlinks.is_empty() {
            return None;
        }
        let count = backlinks.len();
        Some(
            div()
                .mt_8()
                .pt_3()
                .border_t_1()
                .border_color(theme::border_subtle())
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .pb_1()
                        .text_size(px(theme::TEXT_UI_SMALL))
                        .text_color(theme::ink_muted())
                        .child(if count == 1 {
                            "1 linked mention".to_owned()
                        } else {
                            format!("{count} linked mentions")
                        }),
                )
                .children(
                    backlinks
                        .into_iter()
                        .enumerate()
                        .map(|(index, (id, title))| {
                            div()
                                .id(("backlink", index))
                                .px_2()
                                .py_1()
                                .rounded(px(theme::RADIUS_SM))
                                .cursor_pointer()
                                .text_size(px(theme::TEXT_UI))
                                .text_color(theme::ink_secondary())
                                .hover(|s| s.bg(theme::sidebar_hover()).text_color(theme::ink()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.navigate_to(id, true, window, cx);
                                }))
                                .child(format!("↗ {title}"))
                        }),
                )
                .into_any_element(),
        )
    }
}
