//! App-wide actions, key bindings (Obsidian/Notion conventions) and the native menu bar.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, actions};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

actions!(
    dendrite,
    [
        Quit,
        NewNote,
        NewFolder,
        QuickSwitcher,
        CommandPalette,
        GoBack,
        GoForward,
        ToggleSidebar,
        OpenSettings,
        SearchNotes,
        ToggleViewsPanel,
        OpenTrash,
        ToggleTheme,
        ExportNote,
        MoveNoteToTrash,
        InsertLink,
        BlockSelectUp,
        BlockSelectDown,
    ]
);

/// Shortcut hint shown next to commands, e.g. "⌘O" on macOS and "Ctrl+O" elsewhere.
pub(super) fn shortcut_hint(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("secondary-", "⌘")
            .replace("shift-", "⇧")
            .replace("alt-", "⌥")
            .to_uppercase()
    } else {
        keys.replace("secondary-", "Ctrl+")
            .replace("shift-", "Shift+")
            .replace("alt-", "Alt+")
            .to_uppercase()
    }
}

pub(super) const KEYS: &[(&str, &str)] = &[
    ("new-note", "secondary-n"),
    ("quick-switcher", "secondary-o"),
    ("command-palette", "secondary-p"),
    ("go-back", "secondary-["),
    ("go-forward", "secondary-]"),
    ("toggle-sidebar", "secondary-\\"),
    ("settings", "secondary-,"),
    ("search", "secondary-shift-f"),
    ("insert-link", "secondary-k"),
];

pub(super) fn key_for(command: &str) -> Option<&'static str> {
    KEYS.iter()
        .find(|(id, _)| *id == command)
        .map(|(_, keys)| *keys)
}

pub(super) fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-q", Quit, None),
        KeyBinding::new("secondary-n", NewNote, None),
        KeyBinding::new("secondary-shift-n", NewFolder, None),
        KeyBinding::new("secondary-o", QuickSwitcher, None),
        KeyBinding::new("secondary-p", CommandPalette, None),
        KeyBinding::new("secondary-shift-p", CommandPalette, None),
        KeyBinding::new("secondary-\\", ToggleSidebar, None),
        KeyBinding::new("secondary-,", OpenSettings, None),
        KeyBinding::new("secondary-shift-f", SearchNotes, None),
        KeyBinding::new("secondary-shift-l", ToggleTheme, None),
        KeyBinding::new("secondary-alt-left", GoBack, None),
        KeyBinding::new("secondary-alt-right", GoForward, None),
        // Notion: Cmd+K links the selection, otherwise it opens search. The block editor
        // decides which one applies.
        KeyBinding::new("secondary-k", InsertLink, None),
        // Back/forward use Notion's Cmd+[ / Cmd+]. gpui-component binds these to
        // Indent/Outdent inside inputs; the same-context binding registered later wins.
        KeyBinding::new("secondary-[", GoBack, None),
        KeyBinding::new("secondary-]", GoForward, None),
        // Inside a block, Shift+↑/↓ past the edge selects whole blocks (Notion).
        KeyBinding::new("shift-up", BlockSelectUp, Some("BlockInput > Input")),
        KeyBinding::new("shift-down", BlockSelectDown, Some("BlockInput > Input")),
        KeyBinding::new("secondary-[", GoBack, Some("Input")),
        KeyBinding::new("secondary-]", GoForward, Some("Input")),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

pub(super) fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Dendrite".into(),
            items: vec![
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit Dendrite", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Note", NewNote),
                MenuItem::action("New Folder", NewFolder),
                MenuItem::separator(),
                MenuItem::action("Quick Open…", QuickSwitcher),
                MenuItem::action("Search Notes", SearchNotes),
                MenuItem::separator(),
                MenuItem::action("Export Note as Markdown…", ExportNote),
                MenuItem::action("Move Note to Trash", MoveNoteToTrash),
                MenuItem::action("Open Trash", OpenTrash),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Add Link…", InsertLink),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Command Palette…", CommandPalette),
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::action("Toggle Views Panel", ToggleViewsPanel),
                MenuItem::action("Toggle Light/Dark Theme", ToggleTheme),
                MenuItem::separator(),
                MenuItem::action("Back", GoBack),
                MenuItem::action("Forward", GoForward),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_hints_use_platform_glyphs() {
        let hint = shortcut_hint("secondary-shift-f");
        if cfg!(target_os = "macos") {
            assert_eq!(hint, "⌘⇧F");
        } else {
            assert_eq!(hint, "CTRL+SHIFT+F");
        }
        assert_eq!(key_for("quick-switcher"), Some("secondary-o"));
        assert_eq!(key_for("missing"), None);
    }
}
