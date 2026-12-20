use std::collections::{HashMap, HashSet};

use super::theme::SingleLine as _;

use gpui::{
    Context, CursorStyle, EmptyView, MouseButton, Render, SharedString, Window, WindowControlArea,
    div, prelude::*, px,
};
use gpui_component::{
    InteractiveElementExt as _, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::Input,
    tooltip::Tooltip,
};
use notes_domain::{Folder, FolderId, MAX_FOLDER_DEPTH, NoteId};
use notes_i18n::t;

use super::{Editor, context_menu::ContextMenuTarget, icons, settings, theme};
use crate::app_state::NoteHeader;

struct SidebarResize;

const MAX_VISUAL_INDENT_LEVEL: usize = 8;
const INDENT_STEP_PX: f32 = 14.0;

#[derive(Clone, Debug)]
pub(super) enum FolderDraftMode {
    Create { parent_id: Option<FolderId> },
    Rename { id: FolderId },
}

#[derive(Clone, Debug)]
pub(super) enum DragItem {
    Note { id: NoteId, title: SharedString },
    Folder { id: FolderId, name: SharedString },
}

struct DragPreview {
    label: SharedString,
    is_folder: bool,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1p5()
            .max_w(px(220.))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::border_card())
            .rounded(px(theme::RADIUS_MD))
            .shadow(theme::shadow_popover())
            .flex()
            .items_center()
            .gap_1p5()
            .child(icons::icon_sized(
                if self.is_folder {
                    icons::FOLDER
                } else {
                    icons::FILE_TEXT
                },
                13.5,
                theme::ink_secondary(),
            ))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_medium()
                    .text_color(theme::ink())
                    .whitespace_nowrap()
                    .truncate()
                    .child(self.label.clone()),
            )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum SidebarRow {
    Folder {
        id: FolderId,
        name: String,
        depth: usize,
        expanded: bool,
        has_children: bool,
        item_count: usize,
        is_nested: bool,
    },
    Note {
        id: NoteId,
        title: String,
        preview: String,
        depth: usize,
        expanded: bool,
        has_children: bool,
        is_nested: bool,
    },
}

enum StackFrame {
    Folder(FolderId, usize),
    Note(NoteId, usize),
}

/// Flattens folders and nested notes iteratively so 200-level hierarchies never risk stack overflow.
pub(super) fn build_sidebar_rows(
    folders: &[Folder],
    headers: &[NoteHeader],
    preview_for: impl Fn(NoteId) -> String,
    expanded_folders: &HashSet<FolderId>,
    expanded_notes: &HashSet<NoteId>,
    query: &str,
    matched_ids: Option<&HashSet<NoteId>>,
) -> Vec<SidebarRow> {
    if !query.trim().is_empty() {
        return headers
            .iter()
            .filter(|h| matched_ids.is_none_or(|ids| ids.contains(&h.id)))
            .map(|h| SidebarRow::Note {
                id: h.id,
                title: crate::app_state::plain_inline(&crate::app_state::display_title(&h.title)),
                preview: preview_for(h.id),
                depth: 0,
                expanded: false,
                has_children: false,
                is_nested: h.folder_id.is_some() || h.parent_note_id.is_some(),
            })
            .collect();
    }

    let folder_map: HashMap<FolderId, &Folder> = folders.iter().map(|f| (f.id, f)).collect();
    let note_map: HashMap<NoteId, &NoteHeader> = headers.iter().map(|h| (h.id, h)).collect();

    let mut child_folders: HashMap<Option<FolderId>, Vec<FolderId>> = HashMap::new();
    for folder in folders {
        let valid_parent = folder.parent_id.filter(|pid| folder_map.contains_key(pid));
        child_folders
            .entry(valid_parent)
            .or_default()
            .push(folder.id);
    }

    let mut folder_top_notes: HashMap<Option<FolderId>, Vec<NoteId>> = HashMap::new();
    let mut child_notes: HashMap<NoteId, Vec<NoteId>> = HashMap::new();
    for header in headers {
        if let Some(pid) = header.parent_note_id
            && note_map.contains_key(&pid)
            && pid != header.id
        {
            child_notes.entry(pid).or_default().push(header.id);
        } else {
            let valid_folder = header.folder_id.filter(|fid| folder_map.contains_key(fid));
            folder_top_notes
                .entry(valid_folder)
                .or_default()
                .push(header.id);
        }
    }

    let mut stack = Vec::new();
    if let Some(root_notes) = folder_top_notes.get(&None) {
        for &id in root_notes.iter().rev() {
            stack.push(StackFrame::Note(id, 0));
        }
    }
    if let Some(root_folders) = child_folders.get(&None) {
        for &id in root_folders.iter().rev() {
            stack.push(StackFrame::Folder(id, 0));
        }
    }

    let mut rows = Vec::with_capacity(folders.len() + headers.len());
    let mut seen_folders = HashSet::new();
    let mut seen_notes = HashSet::new();

    while let Some(frame) = stack.pop() {
        match frame {
            StackFrame::Folder(id, depth) => {
                if !seen_folders.insert(id) {
                    continue;
                }
                let Some(folder) = folder_map.get(&id) else {
                    continue;
                };
                let sub_folders = child_folders.get(&Some(id)).map_or(&[][..], Vec::as_slice);
                let direct_notes = folder_top_notes
                    .get(&Some(id))
                    .map_or(&[][..], Vec::as_slice);
                let item_count = sub_folders.len() + direct_notes.len();
                let expanded = expanded_folders.contains(&id);
                rows.push(SidebarRow::Folder {
                    id,
                    name: folder.name.clone(),
                    depth,
                    expanded,
                    has_children: item_count > 0,
                    item_count,
                    is_nested: folder.parent_id.is_some(),
                });
                if expanded {
                    for &nid in direct_notes.iter().rev() {
                        stack.push(StackFrame::Note(nid, depth + 1));
                    }
                    for &fid in sub_folders.iter().rev() {
                        stack.push(StackFrame::Folder(fid, depth + 1));
                    }
                }
            }
            StackFrame::Note(id, depth) => {
                if !seen_notes.insert(id) {
                    continue;
                }
                let Some(note) = note_map.get(&id) else {
                    continue;
                };
                let kids = child_notes.get(&id).map_or(&[][..], Vec::as_slice);
                let expanded = expanded_notes.contains(&id);
                rows.push(SidebarRow::Note {
                    id,
                    title: crate::app_state::plain_inline(&crate::app_state::display_title(
                        &note.title,
                    )),
                    preview: preview_for(id),
                    depth,
                    expanded,
                    has_children: !kids.is_empty(),
                    is_nested: note.folder_id.is_some() || note.parent_note_id.is_some(),
                });
                if expanded {
                    for &kid in kids.iter().rev() {
                        stack.push(StackFrame::Note(kid, depth + 1));
                    }
                }
            }
        }
    }

    rows
}

fn visual_indent_px(depth: usize) -> f32 {
    (depth.min(MAX_VISUAL_INDENT_LEVEL) as f32) * INDENT_STEP_PX
}

fn deep_level_badge(depth: usize) -> Option<String> {
    (depth > MAX_VISUAL_INDENT_LEVEL).then(|| format!("L{}", depth + 1))
}

impl Editor {
    pub(super) fn sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self.search.read(cx).value();
        let trimmed_query = query.trim().to_owned();
        let hierarchy_version = self.state.hierarchy_version();
        let matched_ids = if trimmed_query.is_empty() {
            self.sidebar_search_cache = None;
            None
        } else {
            let needs_refresh = self
                .sidebar_search_cache
                .as_ref()
                .is_none_or(|(q, v, _)| q != &trimmed_query || *v != hierarchy_version);
            if needs_refresh {
                let hits = self
                    .state
                    .notes(&trimmed_query)
                    .map(|list| list.into_iter().map(|(id, _)| id).collect::<HashSet<_>>())
                    .ok();
                self.sidebar_search_cache = Some((trimmed_query, hierarchy_version, hits));
            }
            self.sidebar_search_cache
                .as_ref()
                .and_then(|(_, _, hits)| hits.as_ref())
        };
        let rows = build_sidebar_rows(
            self.state.folders(),
            self.state.note_headers(),
            |id| self.state.note_preview(id).to_owned(),
            &self.expanded_folders,
            &self.expanded_notes,
            &query,
            matched_ids,
        );
        let active_id = self.state.note.as_ref().map(|note| note.id);
        let is_macos = cfg!(target_os = "macos");
        let left_pad = if is_macos && !window.is_fullscreen() {
            theme::MACOS_TRAFFIC_LIGHT_PAD
        } else {
            10.0
        };

        let folder_draft_label = match &self.folder_draft {
            Some(FolderDraftMode::Create {
                parent_id: Some(pid),
            }) => {
                let name = self
                    .state
                    .folders()
                    .iter()
                    .find(|f| f.id == *pid)
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| t!("sidebar.folder_fallback"));
                Some(t!("sidebar.new_subfolder_in", name = name))
            }
            Some(FolderDraftMode::Create { parent_id: None }) => Some(t!("sidebar.new_folder")),
            Some(FolderDraftMode::Rename { .. }) => Some(t!("sidebar.rename_folder")),
            None => None,
        };

        let routing_status = if self.provider_configured() {
            settings::routing_status_text(&self.state.settings)
        } else {
            t!("sidebar.choose_model")
        };
        let picker_open = self.picker.open;
        let model_picker = if picker_open {
            Some(self.render_model_picker(cx))
        } else {
            None
        };
        let ai_nudge = if self.needs_provider_setup() {
            Some(self.render_ai_nudge(cx).into_any_element())
        } else {
            None
        };
        let fast_mode = self.state.settings.fast_mode;

        div()
            .h_full()
            .flex_shrink_0()
            .flex()
            .child(
                div()
                    .w(px(self.sidebar_width))
                    .h_full()
                    .flex_shrink_0()
                    .bg(theme::sidebar_bg())
                    .flex()
                    .flex_col()
                    // Integrated translucent header with traffic light clearance and sidebar toggle
                    .child(
                        div()
                            .id("sidebar-header")
                            .h(px(theme::TOP_BAR_HEIGHT))
                            .flex_shrink_0()
                            .pl(px(left_pad))
                            .pr_2p5()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_macos, |bar| {
                                bar.pb(px(2.))
                                    .on_double_click(|_, window, _| window.titlebar_double_click())
                            })
                            .child(
                                Button::new("sidebar-toggle")
                                    .tooltip(t!("sidebar.collapse"))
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
                                        this.sidebar = false;
                                        this.annotations_dirty = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("sidebar-title-drag")
                                    .flex_1()
                                    .h_full()
                                    .window_control_area(WindowControlArea::Drag),
                            ),
                    )
                    // Primary actions stack matching Claude Code sidebar
                    .child(
                        div()
                            .px_2p5()
                            .pt_0p5()
                            .pb_2()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .id("new-note-action")
                                    .h(px(32.))
                                    .px_2p5()
                                    .rounded(px(theme::RADIUS_MD))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(13.5))
                                    .font_medium()
                                    .text_color(theme::ink())
                                    .hover(|s| s.bg(theme::sidebar_hover()))
                                    .active(|s| s.bg(theme::sidebar_active()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let folder_id =
                                            this.state.note.as_ref().and_then(|n| n.folder_id);
                                        this.create_note_in(folder_id, None, window, cx);
                                    }))
                                    .child(icons::icon_sized(
                                        icons::PLUS,
                                        15.0,
                                        theme::ink_secondary(),
                                    ))
                                    .child(t!("sidebar.new_note")),
                            )
                            .child(
                                div()
                                    .id("new-folder-action")
                                    .h(px(32.))
                                    .px_2p5()
                                    .rounded(px(theme::RADIUS_MD))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(13.5))
                                    .text_color(theme::ink_secondary())
                                    .hover(|s| {
                                        s.bg(theme::sidebar_hover()).text_color(theme::ink())
                                    })
                                    .active(|s| s.bg(theme::sidebar_active()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_create_folder(None, window, cx);
                                    }))
                                    .child(icons::icon_sized(
                                        icons::FOLDER_PLUS,
                                        15.0,
                                        theme::ink_muted(),
                                    ))
                                    .child(t!("sidebar.new_folder")),
                            )
                            .child(
                                div()
                                    .h(px(32.))
                                    .px_2p5()
                                    .rounded(px(theme::RADIUS_MD))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .hover(|s| s.bg(theme::sidebar_hover()))
                                    .child(icons::icon_sized(
                                        icons::SEARCH,
                                        15.0,
                                        theme::ink_muted(),
                                    ))
                                    .child(
                                        div().min_w_0().flex_1().child(
                                            Input::new(&self.search)
                                                .appearance(false)
                                                .pl_0()
                                                .small()
                                                .cleanable(true),
                                        ),
                                    )
                                    .when(self.search.read(cx).value().is_empty(), |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(theme::TEXT_UI_TINY))
                                                .text_color(theme::ink_subtle())
                                                .child(super::actions::shortcut_hint(
                                                    "secondary-shift-f",
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("open-trash-action")
                                    .h(px(32.))
                                    .px_2p5()
                                    .rounded(px(theme::RADIUS_MD))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(13.5))
                                    .text_color(theme::ink_secondary())
                                    .hover(|s| {
                                        s.bg(theme::sidebar_hover()).text_color(theme::ink())
                                    })
                                    .active(|s| s.bg(theme::sidebar_active()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_command(
                                            super::palette::Command::OpenTrash,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(icons::icon_sized(
                                        icons::TRASH,
                                        15.0,
                                        theme::ink_muted(),
                                    ))
                                    .child(t!("sidebar.trash")),
                            ),
                    )
                    // Inline folder create/rename box
                    .when_some(folder_draft_label, |col, label| {
                        col.child(
                            div()
                                .mx_2p5()
                                .mb_2()
                                .p_2()
                                .bg(theme::surface_elevated())
                                .border_1()
                                .border_color(theme::border_strong())
                                .rounded(px(theme::RADIUS_MD))
                                .shadow(theme::shadow_chip())
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_medium()
                                        .text_color(theme::ink_muted())
                                        .truncate()
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .bg(theme::surface_subtle())
                                        .border_1()
                                        .border_color(theme::border_subtle())
                                        .rounded(px(theme::RADIUS_SM))
                                        .px_1p5()
                                        .py_0p5()
                                        .capture_key_down(cx.listener(
                                            |this, event: &gpui::KeyDownEvent, _, cx| {
                                                if event.keystroke.key == "escape" {
                                                    this.folder_draft = None;
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .child(
                                            Input::new(&self.folder_input)
                                                .appearance(false)
                                                .small(),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_1()
                                        .child(
                                            Button::new("folder-draft-cancel")
                                                .label(t!("common.cancel"))
                                                .ghost()
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.folder_draft = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("folder-draft-save")
                                                .label(t!("common.save"))
                                                .primary()
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.commit_folder_draft(cx);
                                                })),
                                        ),
                                ),
                        )
                    })
                    // Keep a root drop target even when the list fills the sidebar.
                    .child(
                        div()
                            .id("sidebar-root-drop-header")
                            .mx_2()
                            .mb_1()
                            .h(px(8.))
                            .border_t_1()
                            .border_color(theme::border_sidebar())
                            .flex_shrink_0()
                            .can_drop(|dragged, _, _| dragged.is::<DragItem>())
                            .drag_over::<DragItem>(|style, _, _, _| {
                                style
                                    .bg(theme::drop_target_bg())
                                    .border_color(theme::drop_target_border())
                            })
                            .on_drop(cx.listener(|this, item: &DragItem, _, cx| {
                                this.drop_to_root(item.clone(), cx);
                            })),
                    )
                    // Scrollable single-line tree
                    .child(
                        div()
                            .id("notes")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_2()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(rows.into_iter().map(|row| {
                                match row {
                                    SidebarRow::Folder {
                                        id,
                                        name,
                                        depth,
                                        expanded,
                                        has_children,
                                        item_count,
                                        is_nested,
                                    } => self
                                        .render_folder_row(
                                            id,
                                            name,
                                            depth,
                                            expanded,
                                            has_children,
                                            item_count,
                                            is_nested,
                                            cx,
                                        )
                                        .into_any_element(),
                                    SidebarRow::Note {
                                        id,
                                        title,
                                        preview,
                                        depth,
                                        expanded,
                                        has_children,
                                        is_nested,
                                    } => self
                                        .render_note_row(
                                            id,
                                            title,
                                            preview,
                                            depth,
                                            expanded,
                                            has_children,
                                            is_nested,
                                            active_id == Some(id),
                                            cx,
                                        )
                                        .into_any_element(),
                                }
                            }))
                            .child(
                                div()
                                    .id("sidebar-empty-drop-area")
                                    .flex_1()
                                    .min_h_0()
                                    .can_drop(|dragged, _, _| dragged.is::<DragItem>())
                                    .drag_over::<DragItem>(|style, _, _, _| {
                                        style.bg(theme::drop_target_bg())
                                    })
                                    .on_drop(cx.listener(|this, item: &DragItem, _, cx| {
                                        this.drop_to_root(item.clone(), cx);
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.open_context_menu(
                                                event.position,
                                                ContextMenuTarget::SidebarEmpty,
                                                cx,
                                            );
                                        }),
                                    ),
                            ),
                    )
                    // Bottom utility footer
                    .child(
                        div()
                            .border_t_1()
                            .border_color(theme::border_sidebar())
                            .px_2p5()
                            .py_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when_some(ai_nudge, |bar, nudge| bar.child(nudge))
                            .when_some(
                                self.status.visible_info(std::time::Instant::now()),
                                |bar, info| {
                                    bar.child(
                                        div()
                                            .px_1p5()
                                            .text_size(px(11.))
                                            .text_color(theme::ink_muted())
                                            .whitespace_nowrap()
                                            .truncate()
                                            .child(info),
                                    )
                                },
                            )
                            // Active routing summary: model · tool · reasoning (+ fast mode bolt).
                            // The tooltip exposes the full text when the summary is truncated.
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    // Anchor for the picker: it opens upward from the row's top-left.
                                    .when_some(model_picker, |row, picker| {
                                        row.child(div().absolute().top_0().left_0().child(picker))
                                    })
                                    .child({
                                        let routing_full = routing_status.clone();
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .id("sidebar-routing-status")
                                            .cursor_pointer()
                                            .rounded(px(theme::RADIUS_MD))
                                            .hover(|row| row.bg(theme::sidebar_hover()))
                                            .when(picker_open, |row| {
                                                row.bg(theme::sidebar_active())
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_model_picker(window, cx);
                                            }))
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .px_1p5()
                                            .text_size(px(11.))
                                            .text_color(theme::ink_muted())
                                            .tooltip(move |window, cx| {
                                                let text = routing_full.clone();
                                                Tooltip::element(move |_, _| {
                                                    div()
                                                        .max_w(px(320.))
                                                        .text_size(px(12.))
                                                        .text_color(theme::ink())
                                                        .child(text.clone())
                                                })
                                                .build(window, cx)
                                            })
                                            .when(fast_mode, |row| {
                                                row.child(icons::icon_sized(
                                                    icons::ZAP,
                                                    12.0,
                                                    theme::ink_secondary(),
                                                ))
                                            })
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .line_clamp(1)
                                                    .child(routing_status),
                                            )
                                    })
                                    .child(
                                        Button::new("settings")
                                            .ghost()
                                            .small()
                                            .compact()
                                            .size(px(28.))
                                            .px_0()
                                            .rounded(px(theme::RADIUS_MD))
                                            .tooltip(t!("sidebar.settings"))
                                            .child(icons::icon_sized(
                                                icons::SETTINGS,
                                                14.5,
                                                theme::ink_muted(),
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_settings(window, cx)
                                            })),
                                    ),
                            ),
                    ),
            )
            // 1px divider with a wider grab area.
            .child(
                div()
                    .relative()
                    .w(px(1.))
                    .h_full()
                    .flex_shrink_0()
                    .bg(theme::border_sidebar())
                    .child(
                        div()
                            .id("sidebar-edge-resize")
                            .group("sidebar-edge")
                            .absolute()
                            .top(px(theme::TOP_BAR_HEIGHT))
                            .bottom_0()
                            .left(px(-4.))
                            .w(px(9.))
                            .cursor(CursorStyle::ResizeColumn)
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(|window, cx| {
                                Tooltip::new(t!("sidebar.resize")).build(window, cx)
                            })
                            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| EmptyView))
                            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                // Double-click resets the width.
                                if event.click_count() == 2 {
                                    this.sidebar_width = theme::SIDEBAR_WIDTH;
                                    this.annotations_dirty = true;
                                    this.persist_ui_state();
                                    cx.notify();
                                }
                            }))
                            .on_drag_move(cx.listener(
                                |this, drag: &gpui::DragMoveEvent<SidebarResize>, _, cx| {
                                    let width = f32::from(drag.event.position.x)
                                        .clamp(theme::SIDEBAR_MIN_WIDTH, theme::SIDEBAR_MAX_WIDTH);
                                    if width != this.sidebar_width {
                                        this.sidebar_width = width;
                                        this.annotations_dirty = true;
                                        cx.notify();
                                    }
                                },
                            ))
                            .child(
                                div()
                                    .w(px(2.))
                                    .h_full()
                                    .group_hover("sidebar-edge", |s| s.bg(theme::border_strong())),
                            ),
                    ),
            )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "renders a single flattened folder row directly from SidebarRow fields"
    )]
    fn render_folder_row(
        &self,
        id: FolderId,
        name: String,
        depth: usize,
        expanded: bool,
        has_children: bool,
        item_count: usize,
        is_nested: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let indent = visual_indent_px(depth);
        let badge = deep_level_badge(depth);
        let full_path = self.state.folder_path(id);
        let tooltip_label = if full_path.is_empty() {
            name.clone()
        } else {
            full_path
        };
        let drag_name: SharedString = name.clone().into();
        let at_max_depth = self.state.folder_depth(id) >= MAX_FOLDER_DEPTH;

        div()
            .id(SharedString::from(format!("folder-{}", id.0)))
            .h(px(30.))
            .pl(px(8.0 + indent))
            .pr_2()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(theme::sidebar_bg().opacity(0.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_1p5()
            .hover(|s| s.bg(theme::sidebar_hover()))
            .tooltip(move |window, cx| {
                let text = tooltip_label.clone();
                Tooltip::element(move |_, _| {
                    div()
                        .max_w(px(320.))
                        .text_size(px(12.))
                        .text_color(theme::ink())
                        .child(text.clone())
                })
                .build(window, cx)
            })
            .on_drag(
                DragItem::Folder {
                    id,
                    name: drag_name,
                },
                |item, _, _, cx| {
                    let label = match item {
                        DragItem::Folder { name, .. } => name.clone(),
                        DragItem::Note { title, .. } => title.clone(),
                    };
                    cx.new(|_| DragPreview {
                        label,
                        is_folder: true,
                    })
                },
            )
            .can_drop(
                move |dragged, _, _| match dragged.downcast_ref::<DragItem>() {
                    Some(DragItem::Folder { id: fid, .. }) => *fid != id,
                    Some(DragItem::Note { .. }) => true,
                    None => false,
                },
            )
            .drag_over::<DragItem>(|style, _, _, _| {
                style
                    .bg(theme::drop_target_bg())
                    .border_color(theme::drop_target_border())
            })
            .on_drop(cx.listener(move |this, item: &DragItem, _, cx| {
                this.drop_onto_folder(item.clone(), id, cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.expanded_folders.remove(&id) {
                    this.expanded_folders.insert(id);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_context_menu(
                        event.position,
                        ContextMenuTarget::Folder {
                            id,
                            is_nested,
                            at_max_depth,
                        },
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .w(px(14.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(has_children, |slot| {
                        slot.child(icons::icon_sized(
                            if expanded {
                                icons::CHEVRON_DOWN
                            } else {
                                icons::CHEVRON_RIGHT
                            },
                            12.0,
                            theme::ink_muted(),
                        ))
                    }),
            )
            .child(icons::icon_sized(
                if expanded {
                    icons::FOLDER_OPEN
                } else {
                    icons::FOLDER
                },
                14.5,
                theme::ink_secondary(),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .font_medium()
                    .text_color(theme::ink())
                    .whitespace_nowrap()
                    .truncate()
                    .child(name),
            )
            .when_some(badge, |row, text| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded(px(theme::RADIUS_SM))
                        .bg(theme::segmented_track())
                        .text_size(px(10.))
                        .text_color(theme::ink_muted())
                        .child(text),
                )
            })
            .when(item_count > 0, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(theme::ink_subtle())
                        .child(item_count.to_string()),
                )
            })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "renders a single-line note row directly from SidebarRow fields"
    )]
    fn render_note_row(
        &self,
        id: NoteId,
        title: String,
        preview: String,
        depth: usize,
        expanded: bool,
        has_children: bool,
        is_nested: bool,
        active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let indent = visual_indent_px(depth);
        let badge = deep_level_badge(depth);
        let path = self.state.note_path(id);
        let tooltip_title = title.clone();
        let drag_title: SharedString = title.clone().into();

        div()
            .id(SharedString::from(format!("note-{}", id.0)))
            .h(px(30.))
            .pl(px(8.0 + indent))
            .pr_2()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(theme::sidebar_bg().opacity(0.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_1p5()
            .when(active, |row| row.bg(theme::sidebar_active()))
            .when(!active, |row| row.hover(|s| s.bg(theme::sidebar_hover())))
            .tooltip(move |window, cx| {
                let t = tooltip_title.clone();
                let p = path.clone();
                let prev = preview.clone();
                Tooltip::element(move |_, _| {
                    div()
                        .max_w(px(320.))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_medium()
                                .text_color(theme::ink())
                                .child(t.clone()),
                        )
                        .when(!p.is_empty(), |box_el| {
                            box_el.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::ink_muted())
                                    .child(p.clone()),
                            )
                        })
                        .when(!prev.is_empty(), |box_el| {
                            box_el.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::ink_secondary())
                                    .truncate()
                                    .child(prev.clone()),
                            )
                        })
                })
                .build(window, cx)
            })
            .on_drag(
                DragItem::Note {
                    id,
                    title: drag_title,
                },
                |item, _, _, cx| {
                    let label = match item {
                        DragItem::Note { title, .. } => title.clone(),
                        DragItem::Folder { name, .. } => name.clone(),
                    };
                    cx.new(|_| DragPreview {
                        label,
                        is_folder: false,
                    })
                },
            )
            .can_drop(
                move |dragged, _, _| match dragged.downcast_ref::<DragItem>() {
                    Some(DragItem::Note { id: nid, .. }) => *nid != id,
                    _ => false,
                },
            )
            .drag_over::<DragItem>(|style, _, _, _| {
                style
                    .bg(theme::drop_target_bg())
                    .border_color(theme::drop_target_border())
            })
            .on_drop(cx.listener(move |this, item: &DragItem, _, cx| {
                if let DragItem::Note { id: dragged_id, .. } = item {
                    this.move_note_under_note(*dragged_id, id, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.navigate_to(id, true, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_context_menu(
                        event.position,
                        ContextMenuTarget::Note { id, is_nested },
                        cx,
                    );
                }),
            )
            // Always reserve the chevron slot so leaf notes line up with their expandable siblings.
            .child(
                div()
                    .id(SharedString::from(format!("note-toggle-{}", id.0)))
                    .w(px(14.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(has_children, |slot| {
                        slot.rounded(px(theme::RADIUS_SM))
                            .hover(|s| s.bg(theme::sidebar_active()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.expanded_notes.remove(&id) {
                                        this.expanded_notes.insert(id);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(icons::icon_sized(
                                if expanded {
                                    icons::CHEVRON_DOWN
                                } else {
                                    icons::CHEVRON_RIGHT
                                },
                                12.0,
                                theme::ink_muted(),
                            ))
                    }),
            )
            .child(icons::icon_sized(
                icons::FILE_TEXT,
                14.0,
                if active {
                    theme::ink()
                } else {
                    theme::ink_muted()
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .when(active, |t| t.font_medium().text_color(theme::ink()))
                    .when(!active, |t| t.text_color(theme::ink_secondary()))
                    .single_line()
                    .child(title),
            )
            .when_some(badge, |row, text| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded(px(theme::RADIUS_SM))
                        .bg(theme::segmented_track())
                        .text_size(px(10.))
                        .text_color(theme::ink_muted())
                        .child(text),
                )
            })
    }

    pub(super) fn collapsed_edge_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("sidebar-edge-expand")
            .group("sidebar-expand")
            .absolute()
            .left_0()
            .top(px(theme::TOP_BAR_HEIGHT))
            .bottom_0()
            .w(px(8.))
            .cursor(CursorStyle::ResizeColumn)
            .flex()
            .items_center()
            .justify_start()
            .tooltip(|window, cx| Tooltip::new(t!("sidebar.expand")).build(window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.sidebar = true;
                    this.annotations_dirty = true;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(2.))
                    .h_full()
                    .group_hover("sidebar-expand", |s| s.bg(theme::border_strong())),
            )
    }

    pub(super) fn start_create_folder(
        &mut self,
        parent_id: Option<FolderId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.folder_draft = Some(FolderDraftMode::Create { parent_id });
        if let Some(pid) = parent_id {
            self.expanded_folders.insert(pid);
        }
        self.folder_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn start_rename_folder(
        &mut self,
        id: FolderId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .state
            .folders()
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.name.clone())
            .unwrap_or_default();
        self.folder_draft = Some(FolderDraftMode::Rename { id });
        self.folder_input.update(cx, |input, cx| {
            input.set_value(existing, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn commit_folder_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.folder_draft.clone() else {
            return;
        };
        let name = self.folder_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.status.set_error(t!("sidebar.folder_name_empty"));
            cx.notify();
            return;
        }
        match draft {
            FolderDraftMode::Create { parent_id } => {
                if let Some(folder) = super::report(
                    &mut self.status,
                    self.state.create_folder(&name, parent_id),
                    "",
                ) {
                    self.status.set_info(t!("sidebar.folder_created"));
                    self.expanded_folders.insert(folder.id);
                    if let Some(pid) = parent_id {
                        self.expanded_folders.insert(pid);
                    }
                    self.folder_draft = None;
                }
            }
            FolderDraftMode::Rename { id } => {
                if super::report(&mut self.status, self.state.rename_folder(id, &name), "")
                    .is_some()
                {
                    self.status.set_info(t!("sidebar.folder_renamed"));
                    self.folder_draft = None;
                }
            }
        }
        cx.notify();
    }

    fn drop_to_root(&mut self, item: DragItem, cx: &mut Context<Self>) {
        match item {
            DragItem::Note { id, .. } => {
                let _ = super::report(&mut self.status, self.state.move_note(id, None, None), "");
            }
            DragItem::Folder { id, .. } => {
                let _ = super::report(&mut self.status, self.state.move_folder(id, None), "");
            }
        }
        cx.notify();
    }

    fn drop_onto_folder(&mut self, item: DragItem, target: FolderId, cx: &mut Context<Self>) {
        let ok = match item {
            DragItem::Note { id, .. } => super::report(
                &mut self.status,
                self.state.move_note(id, Some(target), None),
                "",
            )
            .is_some(),
            DragItem::Folder { id, .. } => super::report(
                &mut self.status,
                self.state.move_folder(id, Some(target)),
                "",
            )
            .is_some(),
        };
        if ok {
            self.expanded_folders.insert(target);
        }
        cx.notify();
    }

    fn move_note_under_note(&mut self, dragged: NoteId, target: NoteId, cx: &mut Context<Self>) {
        if super::report(
            &mut self.status,
            self.state.move_note(dragged, None, Some(target)),
            "",
        )
        .is_some()
        {
            self.expanded_notes.insert(target);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_folder(id: u128, name: &str, parent: Option<u128>) -> Folder {
        Folder {
            id: FolderId::from_u128(id),
            name: name.into(),
            parent_id: parent.map(FolderId::from_u128),
            sort_order: 0,
            created_at_ms: 0,
            modified_at_ms: 0,
        }
    }

    fn make_header(
        id: u128,
        title: &str,
        folder: Option<u128>,
        parent: Option<u128>,
    ) -> NoteHeader {
        NoteHeader {
            id: NoteId::from_u128(id),
            title: title.into(),
            folder_id: folder.map(FolderId::from_u128),
            parent_note_id: parent.map(NoteId::from_u128),
            modified_at_ms: 0,
        }
    }

    #[test]
    fn flattens_200_nested_folders_iteratively_and_caps_visual_indent() {
        let mut folders = Vec::with_capacity(200);
        let mut expanded = HashSet::new();
        let mut parent = None;
        for i in 1..=200u128 {
            folders.push(make_folder(i, &format!("F{i}"), parent));
            expanded.insert(FolderId::from_u128(i));
            parent = Some(i);
        }
        let note = make_header(999, "Deep Leaf", Some(200), None);
        let rows = build_sidebar_rows(
            &folders,
            &[note],
            |_| String::new(),
            &expanded,
            &HashSet::new(),
            "",
            None,
        );
        assert_eq!(rows.len(), 201);
        let last = rows.last().unwrap();
        match last {
            SidebarRow::Note { title, depth, .. } => {
                assert_eq!(title, "Deep Leaf");
                assert_eq!(*depth, 200);
                assert_eq!(
                    visual_indent_px(*depth),
                    MAX_VISUAL_INDENT_LEVEL as f32 * INDENT_STEP_PX
                );
                assert_eq!(deep_level_badge(*depth).as_deref(), Some("L201"));
            }
            _ => panic!("expected leaf note"),
        }
    }

    #[test]
    fn search_query_returns_flat_single_line_matching_notes() {
        let folders = vec![make_folder(1, "Work", None)];
        let headers = vec![
            make_header(10, "Alpha", Some(1), None),
            make_header(20, "Beta", Some(1), Some(10)),
        ];
        let mut matched = HashSet::new();
        matched.insert(NoteId::from_u128(20));
        let rows = build_sidebar_rows(
            &folders,
            &headers,
            |_| String::new(),
            &HashSet::new(),
            &HashSet::new(),
            "beta",
            Some(&matched),
        );
        assert_eq!(rows.len(), 1);
        match &rows[0] {
            SidebarRow::Note {
                id,
                depth,
                is_nested,
                ..
            } => {
                assert_eq!(*id, NoteId::from_u128(20));
                assert_eq!(*depth, 0);
                assert!(*is_nested);
            }
            _ => panic!("expected matched note row"),
        }
    }
}
