//! Layout state persisted between launches: last open note, sidebar and theme (Obsidian's
//! workspace.json equivalent).

use std::collections::HashSet;

use gpui::Window;
use notes_domain::{FolderId, NoteId};
use notes_i18n::{LanguagePreference, t};
use serde_json::{Value, json};

use super::{Editor, theme};

const UI_STATE_KEY: &str = "ui_state";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct UiState {
    pub last_note: Option<NoteId>,
    pub sidebar: bool,
    pub sidebar_width: f32,
    pub expanded_folders: Vec<FolderId>,
    pub expanded_notes: Vec<NoteId>,
    pub theme: theme::ThemePreference,
    pub language: LanguagePreference,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            last_note: None,
            sidebar: true,
            sidebar_width: theme::SIDEBAR_WIDTH,
            expanded_folders: Vec::new(),
            expanded_notes: Vec::new(),
            theme: theme::ThemePreference::System,
            language: LanguagePreference::System,
        }
    }
}

fn uuid(value: &Value) -> Option<uuid::Uuid> {
    value
        .as_str()
        .and_then(|text| uuid::Uuid::parse_str(text).ok())
}

impl UiState {
    pub fn to_json(&self) -> String {
        json!({
            "last_note": self.last_note.map(|id| id.0.to_string()),
            "sidebar": self.sidebar,
            "sidebar_width": self.sidebar_width,
            "expanded_folders": self.expanded_folders.iter().map(|id| id.0.to_string()).collect::<Vec<_>>(),
            "expanded_notes": self.expanded_notes.iter().map(|id| id.0.to_string()).collect::<Vec<_>>(),
            "theme": self.theme.as_str(),
            "language": self.language.as_str(),
        })
        .to_string()
    }

    /// Lenient parser: unknown or malformed fields fall back to defaults.
    pub fn from_json(text: &str) -> Self {
        let defaults = Self::default();
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return defaults;
        };
        let ids = |key: &str| -> Vec<uuid::Uuid> {
            value
                .get(key)
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(uuid).collect())
                .unwrap_or_default()
        };
        Self {
            last_note: value.get("last_note").and_then(uuid).map(NoteId),
            sidebar: value
                .get("sidebar")
                .and_then(Value::as_bool)
                .unwrap_or(defaults.sidebar),
            sidebar_width: value
                .get("sidebar_width")
                .and_then(Value::as_f64)
                .map(|width| {
                    (width as f32).clamp(theme::SIDEBAR_MIN_WIDTH, theme::SIDEBAR_MAX_WIDTH)
                })
                .unwrap_or(defaults.sidebar_width),
            expanded_folders: ids("expanded_folders").into_iter().map(FolderId).collect(),
            expanded_notes: ids("expanded_notes").into_iter().map(NoteId).collect(),
            theme: value
                .get("theme")
                .and_then(Value::as_str)
                .map(theme::ThemePreference::parse)
                .unwrap_or(defaults.theme),
            language: value
                .get("language")
                .and_then(Value::as_str)
                .map(LanguagePreference::parse)
                .unwrap_or(defaults.language),
        }
    }
}

impl Editor {
    fn current_ui_state(&self) -> UiState {
        UiState {
            last_note: self.state.note.as_ref().map(|note| note.id),
            sidebar: self.sidebar,
            sidebar_width: self.sidebar_width,
            expanded_folders: self.expanded_folders.iter().copied().collect(),
            expanded_notes: self.expanded_notes.iter().copied().collect(),
            theme: theme::preference(),
            language: notes_i18n::preference(),
        }
    }

    /// Saves layout state; failures are non-fatal and only reported in the status line.
    pub(super) fn persist_ui_state(&mut self) {
        let json = self.current_ui_state().to_json();
        if let Err(error) = self.state.save_ui_setting(UI_STATE_KEY, &json) {
            self.status.set_error(t!(
                "layout.save_failed",
                error = super::error_text::localize(&*error)
            ));
        }
    }

    /// Restores layout state and reopens the last note when it still exists.
    pub(super) fn restore_ui_state(&mut self) {
        let Ok(Some(json)) = self.state.ui_setting(UI_STATE_KEY) else {
            return;
        };
        let saved = UiState::from_json(&json);
        self.sidebar = saved.sidebar;
        self.sidebar_width = saved.sidebar_width;
        let folder_ids: HashSet<FolderId> = self.state.folders().iter().map(|f| f.id).collect();
        self.expanded_folders = saved
            .expanded_folders
            .into_iter()
            .filter(|id| folder_ids.contains(id))
            .collect();
        self.expanded_notes = saved
            .expanded_notes
            .into_iter()
            .filter(|id| self.state.note_exists(*id))
            .collect();
        theme::set_preference(saved.theme);
        notes_i18n::set_preference(saved.language);
        if let Some(id) = saved.last_note
            && self.state.note.as_ref().map(|note| note.id) != Some(id)
            && self.state.note_exists(id)
        {
            let _ = self.state.open(id);
        }
    }

    pub(super) fn toggle_theme(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let next = if theme::is_dark() {
            theme::ThemePreference::Light
        } else {
            theme::ThemePreference::Dark
        };
        self.set_theme(next, window, cx);
    }

    pub(super) fn set_theme(
        &mut self,
        preference: theme::ThemePreference,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        theme::set_preference(preference);
        theme::apply(window, cx);
        self.persist_ui_state();
        window.refresh();
        cx.notify();
    }

    /// Switches the interface language; texts are looked up at render, so a refresh is enough.
    pub(super) fn set_language(
        &mut self,
        preference: LanguagePreference,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        notes_i18n::set_preference(preference);
        self.persist_ui_state();
        cx.set_menus(super::actions::menus());
        window.refresh();
        cx.refresh_windows();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_state_round_trips_and_tolerates_garbage() {
        let state = UiState {
            last_note: Some(NoteId::from_u128(7)),
            sidebar: false,
            sidebar_width: 300.0,
            expanded_folders: vec![FolderId::from_u128(1)],
            expanded_notes: vec![NoteId::from_u128(2)],
            theme: theme::ThemePreference::Dark,
            language: LanguagePreference::Fixed(notes_i18n::Language::Es),
        };
        assert_eq!(UiState::from_json(&state.to_json()), state);
        assert_eq!(UiState::from_json("not json"), UiState::default());
        let partial = UiState::from_json(r#"{"sidebar_width": 9999, "last_note": "nope"}"#);
        assert_eq!(partial.sidebar_width, theme::SIDEBAR_MAX_WIDTH);
        assert_eq!(partial.last_note, None);
        assert!(partial.sidebar);
    }
}
