//! Quick switcher (Cmd+O, Obsidian) / search (Cmd+K, Notion) and command palette (Cmd+P).

use std::ops::Range;

use gpui::{Context, Focusable as _, MouseButton, SharedString, Window, div, prelude::*, px};
use gpui_component::input::{Input, MoveDown, MoveUp};
use notes_domain::{BlockId, MarkAction, NoteId};
use notes_i18n::t;

use super::{
    Editor, actions,
    navigation::{fuzzy_score, rank},
    theme,
};

const MAX_ROWS: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PaletteMode {
    /// Open a note by title.
    Notes,
    /// Run an app command.
    Commands,
    /// Link the selected text in a block to a note or URL.
    Link {
        block_id: BlockId,
        range: Range<usize>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Command {
    NewNote,
    NewFolder,
    QuickSwitcher,
    GoBack,
    GoForward,
    ToggleSidebar,
    ToggleViewsPanel,
    ToggleTheme,
    OpenSettings,
    SearchNotes,
    ExportNote,
    MoveNoteToTrash,
    OpenTrash,
}

/// Each command's keybinding action (if any). Titles are translated by [`command_label`].
pub(super) const COMMANDS: &[(Command, Option<&str>)] = &[
    (Command::NewNote, Some("new-note")),
    (Command::NewFolder, None),
    (Command::QuickSwitcher, Some("quick-switcher")),
    (Command::SearchNotes, Some("search")),
    (Command::GoBack, Some("go-back")),
    (Command::GoForward, Some("go-forward")),
    (Command::ToggleSidebar, Some("toggle-sidebar")),
    (Command::ToggleViewsPanel, None),
    (Command::ToggleTheme, None),
    (Command::ExportNote, None),
    (Command::MoveNoteToTrash, None),
    (Command::OpenTrash, None),
    (Command::OpenSettings, Some("settings")),
];

/// The command's title in the current language. Palette search matches on this text.
pub(super) fn command_label(command: Command) -> String {
    match command {
        Command::NewNote => t!("palette.command.new_note"),
        Command::NewFolder => t!("palette.command.new_folder"),
        Command::QuickSwitcher => t!("palette.command.quick_switcher"),
        Command::GoBack => t!("palette.command.go_back"),
        Command::GoForward => t!("palette.command.go_forward"),
        Command::ToggleSidebar => t!("palette.command.toggle_sidebar"),
        Command::ToggleViewsPanel => t!("palette.command.toggle_views_panel"),
        Command::ToggleTheme => t!("palette.command.toggle_theme"),
        Command::OpenSettings => t!("palette.command.open_settings"),
        Command::SearchNotes => t!("palette.command.search_notes"),
        Command::ExportNote => t!("palette.command.export_note"),
        Command::MoveNoteToTrash => t!("palette.command.move_note_to_trash"),
        Command::OpenTrash => t!("palette.command.open_trash"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PaletteItem {
    Note {
        id: NoteId,
        title: String,
        path: String,
    },
    CreateNote(String),
    Command(Command),
    LinkUrl(String),
}

pub(super) struct PaletteState {
    pub mode: PaletteMode,
    pub selected: usize,
}

/// A note the palette can offer: id, title and breadcrumb path.
pub(super) type PaletteNote = (NoteId, String, String);

pub(super) fn looks_like_url(text: &str) -> bool {
    let text = text.trim();
    !text.contains(char::is_whitespace)
        && (text.starts_with("http://")
            || text.starts_with("https://")
            || text.starts_with("mailto:")
            || (text.contains('.') && !text.starts_with('.') && !text.ends_with('.')))
}

/// Items for `mode` and `query`. `notes` should be ordered by recency (recently visited first,
/// then recently modified); an empty query keeps that order like Obsidian's switcher.
pub(super) fn palette_items(
    mode: &PaletteMode,
    query: &str,
    notes: Vec<PaletteNote>,
    current: Option<NoteId>,
) -> Vec<PaletteItem> {
    let query = query.trim();
    match mode {
        PaletteMode::Commands => rank(query, COMMANDS.iter(), |(command, _)| {
            command_label(*command)
        })
        .into_iter()
        .map(|(command, _)| PaletteItem::Command(*command))
        .collect(),
        PaletteMode::Notes | PaletteMode::Link { .. } => {
            let link = matches!(mode, PaletteMode::Link { .. });
            let candidates = notes
                .into_iter()
                .filter(|(id, _, _)| !link || Some(*id) != current);
            let ranked = if query.is_empty() {
                candidates.collect::<Vec<_>>()
            } else {
                // Title matches rank above path-only matches.
                let mut scored: Vec<(i64, PaletteNote)> = candidates
                    .filter_map(|note| {
                        let title = fuzzy_score(query, &note.1).map(|s| s + 10_000);
                        let path = fuzzy_score(query, &format!("{} {}", note.2, note.1));
                        title.or(path).map(|score| (score, note))
                    })
                    .collect();
                scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
                scored.into_iter().map(|(_, note)| note).collect()
            };
            let exact = ranked
                .iter()
                .any(|(_, title, _)| title.eq_ignore_ascii_case(query));
            let mut items: Vec<PaletteItem> = Vec::new();
            if link && looks_like_url(query) {
                items.push(PaletteItem::LinkUrl(query.to_owned()));
            }
            items.extend(
                ranked
                    .into_iter()
                    .take(MAX_ROWS * 4)
                    .map(|(id, title, path)| PaletteItem::Note { id, title, path }),
            );
            if !query.is_empty() && !exact && !(link && looks_like_url(query)) {
                items.push(PaletteItem::CreateNote(query.to_owned()));
            }
            items
        }
    }
}

impl Editor {
    pub(super) fn open_palette(
        &mut self,
        mode: PaletteMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.palette = Some(PaletteState { mode, selected: 0 });
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.refocus_editor(window, cx);
            cx.notify();
        }
    }

    fn palette_notes(&self) -> Vec<PaletteNote> {
        let current = self.state.note.as_ref().map(|n| n.id);
        let headers = self.state.note_headers();
        let mut ordered: Vec<NoteId> = self.nav.recent(current, 20);
        ordered.retain(|id| headers.iter().any(|h| h.id == *id));
        for header in headers {
            if !ordered.contains(&header.id) {
                ordered.push(header.id);
            }
        }
        ordered
            .into_iter()
            .filter_map(|id| {
                let header = headers.iter().find(|h| h.id == id)?;
                Some((
                    id,
                    crate::app_state::display_title(&header.title),
                    self.state.note_path(id),
                ))
            })
            .collect()
    }

    pub(super) fn current_palette_items(&self, cx: &Context<Self>) -> Vec<PaletteItem> {
        let Some(palette) = &self.palette else {
            return Vec::new();
        };
        let query = self.palette_input.read(cx).value();
        palette_items(
            &palette.mode,
            &query,
            self.palette_notes(),
            self.state.note.as_ref().map(|n| n.id),
        )
    }

    pub(super) fn move_palette_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.current_palette_items(cx).len().min(MAX_ROWS);
        if let Some(palette) = self.palette.as_mut()
            && count > 0
        {
            palette.selected =
                (palette.selected as isize + delta).rem_euclid(count as isize) as usize;
            cx.notify();
        }
    }

    pub(super) fn confirm_palette(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.current_palette_items(cx);
        let Some(palette) = self.palette.take() else {
            return;
        };
        let Some(item) = items.get(index.unwrap_or(palette.selected)).cloned() else {
            self.palette = Some(palette);
            return;
        };
        match (palette.mode, item) {
            (PaletteMode::Link { block_id, range }, PaletteItem::Note { id, .. }) => {
                self.link_block_range(block_id, range, format!("dendrite:{}", id.0), window, cx);
            }
            (PaletteMode::Link { block_id, range }, PaletteItem::LinkUrl(url)) => {
                let url = if url.contains("://") || url.starts_with("mailto:") {
                    url
                } else {
                    format!("https://{url}")
                };
                self.link_block_range(block_id, range, url, window, cx);
            }
            (PaletteMode::Link { block_id, range }, PaletteItem::CreateNote(title)) => {
                let source = self.state.note.as_ref().map(|n| n.id);
                if let Some(id) = self.create_titled_note(&title) {
                    // Return to the source note and link the selection to the new page.
                    if let Some(source) = source
                        && self.navigate_to(source, false, window, cx)
                    {
                        self.link_block_range(
                            block_id,
                            range,
                            format!("dendrite:{}", id.0),
                            window,
                            cx,
                        );
                    }
                }
            }
            (_, PaletteItem::Note { id, .. }) => {
                self.navigate_to(id, true, window, cx);
            }
            (_, PaletteItem::CreateNote(title)) => {
                let from = self.state.note.as_ref().map(|n| n.id);
                if self.flush_editor(cx)
                    && let Some(id) = self.create_titled_note(&title)
                {
                    self.nav.visit(from, id);
                    self.show_settings = false;
                    self.reveal_active_ancestors();
                    self.load_editor(window, cx);
                    self.focus_note_start(window, cx);
                    self.persist_ui_state();
                }
            }
            (_, PaletteItem::Command(command)) => self.run_command(command, window, cx),
            (_, PaletteItem::LinkUrl(_)) => {}
        }
        if self.palette.is_none() && !self.show_settings {
            let input_focused = self
                .blocks
                .active_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            if !input_focused && !self.search.read(cx).focus_handle(cx).is_focused(window) {
                self.refocus_editor(window, cx);
            }
        }
        cx.notify();
    }

    fn link_block_range(
        &mut self,
        block_id: BlockId,
        range: Range<usize>,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_empty() {
            return;
        }
        self.push_block_undo();
        if self
            .blocks
            .doc
            .apply_mark(block_id, range.clone(), MarkAction::SetLink(Some(target)))
        {
            self.focus_block(block_id, Some(range.end), window, cx);
            self.commit_block_document(window, cx);
        }
    }

    pub(super) fn render_palette(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let palette = self.palette.as_ref()?;
        let items = self.current_palette_items(cx);
        let selected = palette.selected.min(items.len().saturating_sub(1));
        let placeholder_hint: SharedString = match palette.mode {
            PaletteMode::Notes => t!("palette.hint_open").into(),
            PaletteMode::Commands => t!("palette.hint_run").into(),
            PaletteMode::Link { .. } => t!("palette.hint_link").into(),
        };
        let rows = items
            .into_iter()
            .take(MAX_ROWS)
            .enumerate()
            .map(|(index, item)| {
                let (title, detail, hint): (SharedString, Option<SharedString>, Option<String>) =
                    match &item {
                        PaletteItem::Note { title, path, .. } => (
                            title.clone().into(),
                            (!path.is_empty()).then(|| path.clone().into()),
                            None,
                        ),
                        PaletteItem::CreateNote(title) => {
                            (t!("palette.create_note", title = title).into(), None, None)
                        }
                        PaletteItem::LinkUrl(url) => {
                            (t!("palette.link_to", url = url).into(), None, None)
                        }
                        PaletteItem::Command(command) => {
                            let (_, key) = COMMANDS.iter().find(|(c, _)| c == command).copied()?;
                            (
                                command_label(*command).into(),
                                None,
                                key.and_then(actions::key_for).map(actions::shortcut_hint),
                            )
                        }
                    };
                let active = index == selected;
                Some(
                    div()
                        .id(("palette-row", index))
                        .h(px(36.))
                        .px_3()
                        .mx_1p5()
                        .rounded(px(theme::RADIUS_SM))
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .when(active, |row| row.bg(theme::sidebar_active()))
                        .hover(|row| row.bg(theme::sidebar_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.confirm_palette(Some(index), window, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(14.))
                                        .text_color(theme::ink())
                                        .child(title),
                                )
                                .when_some(detail, |row, detail| {
                                    row.child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(theme::ink_subtle())
                                            .child(detail),
                                    )
                                }),
                        )
                        .when_some(hint, |row, hint| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(theme::ink_subtle())
                                    .child(hint),
                            )
                        })
                        .into_any_element(),
                )
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
        let empty = rows.is_empty();
        Some(
            div()
                .id("palette-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(0.18))
                .flex()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                )
                .child(
                    div()
                        .id("palette")
                        .mt(px(96.))
                        .w(px(580.))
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
                        .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                            cx.stop_propagation();
                            this.move_palette_selection(-1, cx);
                        }))
                        .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                            cx.stop_propagation();
                            this.move_palette_selection(1, cx);
                        }))
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(theme::border_subtle())
                                .child(
                                    Input::new(&self.palette_input)
                                        .appearance(false)
                                        .text_size(px(15.)),
                                ),
                        )
                        .child(
                            div()
                                .id("palette-rows")
                                .py_1p5()
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .children(rows)
                                .when(empty, |list| {
                                    list.child(
                                        div()
                                            .px_4()
                                            .py_3()
                                            .text_size(px(13.))
                                            .text_color(theme::ink_muted())
                                            .child(t!("palette.no_matches")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .px_3()
                                .py_1p5()
                                .border_t_1()
                                .border_color(theme::border_subtle())
                                .text_size(px(11.5))
                                .text_color(theme::ink_subtle())
                                .child(placeholder_hint),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(n: u128, title: &str, path: &str) -> PaletteNote {
        (NoteId::from_u128(n), title.into(), path.into())
    }

    #[test]
    fn empty_query_keeps_recency_order_and_offers_no_creation() {
        let notes = vec![note(1, "Recent", ""), note(2, "Older", "")];
        let items = palette_items(&PaletteMode::Notes, "", notes, None);
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], PaletteItem::Note { title, .. } if title == "Recent"));
    }

    #[test]
    fn title_matches_rank_above_path_matches_and_unknown_titles_can_be_created() {
        let notes = vec![
            note(1, "Groceries", "Plans / Trip"),
            note(2, "Trip budget", ""),
        ];
        let items = palette_items(&PaletteMode::Notes, "trip", notes.clone(), None);
        assert!(matches!(&items[0], PaletteItem::Note { title, .. } if title == "Trip budget"));
        assert!(matches!(&items[1], PaletteItem::Note { title, .. } if title == "Groceries"));
        assert_eq!(items.last(), Some(&PaletteItem::CreateNote("trip".into())));

        let exact = palette_items(&PaletteMode::Notes, "trip budget", notes, None);
        assert!(
            !exact
                .iter()
                .any(|item| matches!(item, PaletteItem::CreateNote(_)))
        );
    }

    #[test]
    fn link_mode_offers_urls_and_hides_the_current_note() {
        let notes = vec![note(1, "Self", ""), note(2, "Other", "")];
        let mode = PaletteMode::Link {
            block_id: BlockId::new(),
            range: 0..3,
        };
        let items = palette_items(&mode, "", notes.clone(), Some(NoteId::from_u128(1)));
        assert_eq!(items.len(), 1);
        let url = palette_items(&mode, "example.com", notes, None);
        assert_eq!(url[0], PaletteItem::LinkUrl("example.com".into()));
        assert!(!url.iter().any(|i| matches!(i, PaletteItem::CreateNote(_))));
        assert!(!looks_like_url("two words.txt"));
        assert!(looks_like_url("https://dendrite.dev/docs"));
    }

    #[test]
    fn commands_filter_fuzzily() {
        let items = palette_items(&PaletteMode::Commands, "sidebar", vec![], None);
        assert_eq!(items[0], PaletteItem::Command(Command::ToggleSidebar));
        let all = palette_items(&PaletteMode::Commands, "", vec![], None);
        assert_eq!(all.len(), COMMANDS.len());
    }
}
