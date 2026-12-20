//! Editor-level commands shared by key bindings, the menu bar and the command palette.

use gpui::{Context, InteractiveElement, Window};
use notes_domain::NoteId;
use notes_i18n::t;

use super::{
    Editor, actions,
    palette::{Command, PaletteMode},
    report,
};

impl Editor {
    /// Opens `id`, saving the current note first. `record` adds the move to back/forward
    /// history (user navigation); history traversal itself passes `false`.
    pub(super) fn navigate_to(
        &mut self,
        id: NoteId,
        record: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let from = self.state.note.as_ref().map(|note| note.id);
        if from == Some(id) {
            if self.show_settings || self.trash_open {
                self.show_settings = false;
                self.trash_open = false;
                cx.notify();
            }
            return true;
        }
        if !self.flush_editor(cx) || report(&mut self.status, self.state.open(id), "").is_none() {
            cx.notify();
            return false;
        }
        if record {
            self.nav.visit(from, id);
        }
        self.show_settings = false;
        self.trash_open = false;
        self.reveal_active_ancestors();
        self.load_editor(window, cx);
        self.focus_note_start(window, cx);
        self.persist_ui_state();
        cx.notify();
        true
    }

    pub(super) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.state.note.as_ref().map(|note| note.id);
        let target = {
            let state = &self.state;
            self.nav.back(current, |id| state.note_exists(id))
        };
        if let Some(id) = target {
            self.navigate_to(id, false, window, cx);
        }
    }

    pub(super) fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.state.note.as_ref().map(|note| note.id);
        let target = {
            let state = &self.state;
            self.nav.forward(current, |id| state.note_exists(id))
        };
        if let Some(id) = target {
            self.navigate_to(id, false, window, cx);
        }
    }

    /// Creates and opens a note titled `title`; history is recorded by the caller.
    pub(super) fn create_titled_note(&mut self, title: &str) -> Option<NoteId> {
        if !self.flush_editor_without_context() {
            return None;
        }
        report(&mut self.status, self.state.create_titled(title), "")
    }

    fn flush_editor_without_context(&mut self) -> bool {
        self.flush_note()
    }

    /// Puts the caret in the first editable block of the open note (Notion focuses a page when
    /// it opens), or focuses the editor root when there is no note, so shortcuts always work.
    pub(super) fn focus_note_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .blocks
            .focused_block
            .filter(|_| self.state.note.is_some())
        {
            Some(id) => {
                let at_end = self
                    .blocks
                    .doc
                    .get(id)
                    .map(|block| block.plain_text().len());
                // Notion puts the caret at the end of the first line of a fresh page.
                self.focus_block(id, at_end, window, cx);
            }
            None => window.focus(&self.focus_handle),
        }
    }

    /// Returns keyboard focus to the focused block after an overlay closes.
    pub(super) fn refocus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_settings || self.state.note.is_none() {
            window.focus(&self.focus_handle);
            return;
        }
        if let Some(id) = self.blocks.focused_block {
            let cursor = self.blocks.active_input.read(cx).cursor();
            self.focus_block(id, Some(cursor), window, cx);
        } else {
            window.focus(&self.focus_handle);
        }
    }

    pub(super) fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.state.note.as_ref().map(|note| note.id);
        let folder_id = self.state.note.as_ref().and_then(|note| note.folder_id);
        self.create_note_in(folder_id, None, window, cx);
        if let Some(to) = self.state.note.as_ref().map(|note| note.id) {
            self.nav.visit(from, to);
            self.focus_note_start(window, cx);
        }
    }

    pub(super) fn move_note_to_trash(
        &mut self,
        id: NoteId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_active = self.state.note.as_ref().is_some_and(|note| note.id == id);
        if was_active && !self.flush_editor(cx) {
            cx.notify();
            return;
        }
        if report(
            &mut self.status,
            self.state.delete_note_by_id(id),
            t!("app.moved_to_trash"),
        )
        .is_some()
        {
            self.nav.forget(id);
            if was_active {
                self.load_editor(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = true;
        self.search.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        self.annotations_dirty = true;
        self.persist_ui_state();
        cx.notify();
    }

    pub(super) fn run_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            Command::NewNote => self.new_note(window, cx),
            Command::NewFolder => {
                self.sidebar = true;
                self.start_create_folder(None, window, cx);
            }
            Command::QuickSwitcher => self.open_palette(PaletteMode::Notes, window, cx),
            Command::GoBack => self.go_back(window, cx),
            Command::GoForward => self.go_forward(window, cx),
            Command::ToggleSidebar => self.toggle_sidebar(cx),
            Command::ToggleViewsPanel => {
                if self.state.note.is_some() {
                    self.views_panel = !self.views_panel;
                    self.annotations_dirty = true;
                    cx.notify();
                }
            }
            Command::ToggleTheme => self.toggle_theme(window, cx),
            Command::OpenSettings => {
                if !self.show_settings {
                    self.toggle_settings(window, cx);
                }
            }
            Command::SearchNotes => self.focus_search(window, cx),
            Command::ExportNote => {
                if let Some(id) = self.state.note.as_ref().map(|note| note.id) {
                    self.export_note_by_id(id, window, cx);
                }
            }
            Command::MoveNoteToTrash => {
                if let Some(id) = self.state.note.as_ref().map(|note| note.id) {
                    self.move_note_to_trash(id, window, cx);
                }
            }
            Command::OpenTrash => {
                self.trash_open = true;
                self.show_settings = false;
                cx.notify();
            }
        }
    }

    /// Cmd+K: link the selected text (Notion) or, without a selection, open search.
    pub(super) fn insert_link_or_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((block_id, range)) = self.active_text_selection(window, cx) {
            self.open_palette(PaletteMode::Link { block_id, range }, window, cx);
        } else {
            self.open_palette(PaletteMode::Notes, window, cx);
        }
    }

    /// Registers handlers for app-wide actions on the editor root.
    pub(super) fn bind_actions<E: InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element
            .on_action(cx.listener(|this, _: &actions::Quit, _, cx| {
                this.persist_ui_state();
                if this.flush_editor(cx) {
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|this, _: &actions::NewNote, window, cx| {
                this.run_command(Command::NewNote, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::NewFolder, window, cx| {
                this.run_command(Command::NewFolder, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::QuickSwitcher, window, cx| {
                this.run_command(Command::QuickSwitcher, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &actions::CommandPalette, window, cx| {
                    this.open_palette(PaletteMode::Commands, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &actions::GoBack, window, cx| {
                this.run_command(Command::GoBack, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::GoForward, window, cx| {
                this.run_command(Command::GoForward, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleSidebar, window, cx| {
                this.run_command(Command::ToggleSidebar, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::OpenSettings, window, cx| {
                this.run_command(Command::OpenSettings, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::SearchNotes, window, cx| {
                this.run_command(Command::SearchNotes, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &actions::ToggleViewsPanel, window, cx| {
                    this.run_command(Command::ToggleViewsPanel, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &actions::ToggleTheme, window, cx| {
                this.run_command(Command::ToggleTheme, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::ExportNote, window, cx| {
                this.run_command(Command::ExportNote, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &actions::MoveNoteToTrash, window, cx| {
                    this.run_command(Command::MoveNoteToTrash, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &actions::OpenTrash, window, cx| {
                this.run_command(Command::OpenTrash, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::InsertLink, window, cx| {
                this.insert_link_or_search(window, cx)
            }))
    }
}
