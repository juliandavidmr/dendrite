use gpui::{
    Context, MouseButton, Pixels, Point, SharedString, Window, anchored, deferred, div, prelude::*,
    px,
};
use gpui_component::StyledExt;
use notes_domain::{FolderId, NoteId};
use notes_i18n::t;

use super::{Editor, icons, report, theme};

#[derive(Clone, Debug)]
pub(super) enum ContextMenuTarget {
    Note {
        id: NoteId,
        is_nested: bool,
    },
    Folder {
        id: FolderId,
        is_nested: bool,
        at_max_depth: bool,
    },
    SidebarEmpty,
}

#[derive(Clone, Debug)]
pub(super) struct ContextMenuState {
    pub position: Point<Pixels>,
    pub target: ContextMenuTarget,
    pub confirm_delete: bool,
}

impl Editor {
    pub(super) fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        target: ContextMenuTarget,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenuState {
            position,
            target,
            confirm_delete: false,
        });
        cx.notify();
    }

    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn render_context_menu(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let state = self.context_menu.clone()?;
        let menu_content = match state.target {
            ContextMenuTarget::Note { id, is_nested } => {
                let folder_for_sub = self
                    .state
                    .note_headers()
                    .iter()
                    .find(|h| h.id == id)
                    .and_then(|h| h.folder_id);
                let mut panel = menu_panel().child(menu_row(
                    "ctx-new-subnote",
                    icons::PLUS,
                    t!("menu.new_subnote"),
                    false,
                    false,
                    false,
                    cx.listener(move |this, _, window, cx| {
                        this.context_menu = None;
                        this.expanded_notes.insert(id);
                        this.create_note_in(folder_for_sub, Some(id), window, cx);
                    }),
                ));
                if is_nested {
                    panel = panel.child(menu_row(
                        "ctx-note-move-root",
                        icons::CORNER_UP_LEFT,
                        t!("menu.move_to_root"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            if report(&mut this.status, this.state.move_note(id, None, None), "")
                                .is_some()
                            {
                                this.status.set_info(t!("menu.note_moved_to_root"));
                            }
                            cx.notify();
                        }),
                    ));
                }
                panel = panel
                    .child(menu_row(
                        "ctx-note-export",
                        icons::DOWNLOAD,
                        t!("menu.export_markdown"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.export_note_by_id(id, window, cx);
                            cx.notify();
                        }),
                    ))
                    .child(menu_row(
                        "ctx-note-duplicate",
                        icons::COPY,
                        t!("menu.duplicate"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            let from = this.state.note.as_ref().map(|n| n.id);
                            if this.flush_editor(cx)
                                && let Some(copy) =
                                    report(&mut this.status, this.state.duplicate_note(id), "")
                            {
                                this.nav.visit(from, copy);
                                this.reveal_active_ancestors();
                                this.load_editor(window, cx);
                                this.focus_note_start(window, cx);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(menu_row(
                        "ctx-note-copy-link",
                        icons::CORNER_UP_LEFT,
                        t!("menu.copy_link"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            let title = this
                                .state
                                .note_headers()
                                .iter()
                                .find(|h| h.id == id)
                                .map(|h| crate::app_state::display_title(&h.title))
                                .unwrap_or_default();
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!(
                                "[{title}](dendrite:{})",
                                id.0
                            )));
                            this.status.set_info(t!("menu.link_copied"));
                            cx.notify();
                        }),
                    ))
                    .child(menu_separator())
                    .child(menu_row(
                        "ctx-note-delete",
                        icons::TRASH,
                        t!("menu.move_to_trash"),
                        true,
                        false,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.move_note_to_trash(id, window, cx);
                        }),
                    ));
                panel
            }
            ContextMenuTarget::Folder {
                id,
                is_nested,
                at_max_depth,
            } => {
                let mut panel = menu_panel()
                    .child(menu_row(
                        "ctx-folder-new-note",
                        icons::PLUS,
                        t!("menu.new_note_in_folder"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.expanded_folders.insert(id);
                            this.create_note_in(Some(id), None, window, cx);
                        }),
                    ))
                    .child(menu_row(
                        "ctx-folder-new-sub",
                        icons::FOLDER_PLUS,
                        if at_max_depth {
                            t!("menu.new_subfolder_max_depth")
                        } else {
                            t!("menu.new_subfolder")
                        },
                        false,
                        false,
                        at_max_depth,
                        cx.listener(move |this, _, window, cx| {
                            if at_max_depth {
                                return;
                            }
                            this.context_menu = None;
                            this.start_create_folder(Some(id), window, cx);
                        }),
                    ))
                    .child(menu_row(
                        "ctx-folder-rename",
                        icons::PENCIL,
                        t!("menu.rename_folder"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.start_rename_folder(id, window, cx);
                        }),
                    ));
                if is_nested {
                    panel = panel.child(menu_row(
                        "ctx-folder-move-root",
                        icons::CORNER_UP_LEFT,
                        t!("menu.move_to_root"),
                        false,
                        false,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            if report(&mut this.status, this.state.move_folder(id, None), "")
                                .is_some()
                            {
                                this.status.set_info(t!("menu.folder_moved_to_root"));
                            }
                            cx.notify();
                        }),
                    ));
                }
                panel = panel.child(menu_separator()).child(menu_row(
                    "ctx-folder-delete",
                    icons::TRASH,
                    if state.confirm_delete {
                        t!("menu.confirm_delete_folder")
                    } else {
                        t!("menu.delete_folder")
                    },
                    true,
                    state.confirm_delete,
                    false,
                    cx.listener(move |this, _, _, cx| {
                        let confirmed =
                            this.context_menu.as_ref().is_some_and(|m| m.confirm_delete);
                        if !confirmed {
                            if let Some(menu) = this.context_menu.as_mut() {
                                menu.confirm_delete = true;
                            }
                            cx.notify();
                            return;
                        }
                        this.context_menu = None;
                        if report(&mut this.status, this.state.delete_folder(id), "").is_some() {
                            this.status.set_info(t!("menu.folder_deleted"));
                        }
                        cx.notify();
                    }),
                ));
                panel
            }
            ContextMenuTarget::SidebarEmpty => menu_panel()
                .child(menu_row(
                    "ctx-empty-new-note",
                    icons::PLUS,
                    t!("menu.new_note"),
                    false,
                    false,
                    false,
                    cx.listener(|this, _, window, cx| {
                        this.context_menu = None;
                        this.create_note_in(None, None, window, cx);
                    }),
                ))
                .child(menu_row(
                    "ctx-empty-new-folder",
                    icons::FOLDER_PLUS,
                    t!("menu.new_folder"),
                    false,
                    false,
                    false,
                    cx.listener(|this, _, window, cx| {
                        this.context_menu = None;
                        this.start_create_folder(None, window, cx);
                    }),
                )),
        };

        Some(
            deferred(
                div()
                    .id("context-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_context_menu(cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_context_menu(cx);
                        }),
                    )
                    .child(
                        anchored()
                            .position(state.position)
                            .snap_to_window_with_margin(px(8.))
                            .child(menu_content),
                    ),
            )
            .with_priority(10),
        )
    }
}

fn menu_panel() -> gpui::Stateful<gpui::Div> {
    div()
        .id("context-menu-panel")
        .min_w(px(204.))
        .bg(theme::surface_elevated())
        .border_1()
        .border_color(theme::border_card())
        .rounded(px(theme::RADIUS_LG))
        .shadow(theme::shadow_popover())
        .p_1()
        .flex()
        .flex_col()
        .gap_0p5()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

fn menu_separator() -> gpui::Div {
    div().h(px(1.)).mx_1().my_1().bg(theme::border_subtle())
}

fn menu_row(
    id: &'static str,
    icon_path: &'static str,
    label: String,
    destructive: bool,
    armed: bool,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let fg = if disabled {
        theme::ink_subtle()
    } else if destructive {
        theme::danger()
    } else {
        theme::ink()
    };
    let icon_color = if disabled {
        theme::ink_subtle()
    } else if destructive {
        theme::danger()
    } else {
        theme::ink_secondary()
    };

    div()
        .id(SharedString::from(id))
        .h(px(30.))
        .px_2p5()
        .rounded(px(theme::RADIUS_SM))
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(13.))
        .text_color(fg)
        .when(armed, |s| s.bg(theme::tint_danger()).font_medium())
        .when(!disabled && !armed, |s| {
            s.cursor_pointer().hover(move |h| {
                h.bg(if destructive {
                    theme::tint_danger()
                } else {
                    theme::sidebar_hover()
                })
            })
        })
        .when(disabled, |s| s.opacity(0.6))
        .when(!disabled, |s| s.on_click(on_click))
        .child(icons::icon_sized(icon_path, 14.0, icon_color))
        .child(label)
}
