//! Typed status line: routine info versus errors that must stay visible until dismissed.

use std::time::{Duration, Instant};

use gpui::SharedString;

/// How long a routine info message stays in the footer before it fades away.
pub(super) const INFO_TTL: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StatusKind {
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub(super) struct Status {
    text: SharedString,
    kind: StatusKind,
    since: Instant,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            text: SharedString::default(),
            kind: StatusKind::Info,
            since: Instant::now(),
        }
    }
}

impl Status {
    pub fn error(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            kind: StatusKind::Error,
            since: Instant::now(),
        }
    }

    pub fn info(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            kind: StatusKind::Info,
            since: Instant::now(),
        }
    }

    /// Replaces the status with an info message unless an error is showing: errors are only
    /// cleared by [`Status::dismiss`] or replaced by a newer error.
    pub fn set_info(&mut self, text: impl Into<SharedString>) {
        if !self.is_error() {
            *self = Self::info(text);
        }
    }

    pub fn set_error(&mut self, text: impl Into<SharedString>) {
        *self = Self::error(text);
    }

    pub fn dismiss(&mut self) {
        *self = Self::default();
    }

    pub fn is_error(&self) -> bool {
        self.kind == StatusKind::Error && !self.text.is_empty()
    }

    pub fn error_text(&self) -> Option<SharedString> {
        self.is_error().then(|| self.text.clone())
    }

    /// Info text still worth showing at `now`; errors are reported separately.
    pub fn visible_info(&self, now: Instant) -> Option<SharedString> {
        (self.kind == StatusKind::Info
            && !self.text.is_empty()
            && now.saturating_duration_since(self.since) < INFO_TTL)
            .then(|| self.text.clone())
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_survive_routine_info_until_dismissed() {
        let mut status = Status::default();
        status.set_info("Exported Markdown");
        assert_eq!(status.text(), "Exported Markdown");
        status.set_error("Folder name cannot be empty");
        status.set_info("");
        status.set_info("Undone");
        assert_eq!(
            status.error_text().as_ref().map(|t| t.as_ref()),
            Some("Folder name cannot be empty")
        );
        status.set_error("database is locked");
        assert_eq!(
            status.error_text().as_ref().map(|t| t.as_ref()),
            Some("database is locked")
        );
        status.dismiss();
        assert!(!status.is_error());
        status.set_info("Undone");
        assert_eq!(status.text(), "Undone");
    }

    #[test]
    fn info_expires_but_errors_do_not() {
        let info = Status::info("Undone");
        let now = Instant::now();
        assert!(info.visible_info(now).is_some());
        assert!(info.visible_info(now + INFO_TTL).is_none());
        let error = Status::error("Note no longer exists");
        assert!(error.visible_info(now).is_none());
        assert!(error.error_text().is_some());
    }
}
