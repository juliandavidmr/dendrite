//! Persistent notifications (the bell). One per dedupe key; muted keys never come back.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::tools::ToolId;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NotificationKind {
    ToolMissing {
        tool: ToolId,
    },
    ToolNeedsAuth {
        tool: ToolId,
    },
    ToolOutdated {
        tool: ToolId,
        found: String,
        min: String,
    },
    /// A confirmed "ordered by stack" claim stopped holding after facts changed.
    StackOutOfOrder {
        note_id: String,
        note_title: String,
    },
    /// A PR referenced in a note changed state (e.g. merged).
    PrStateChanged {
        note_id: String,
        entity_key: String,
        from: String,
        to: String,
    },
}

impl NotificationKind {
    pub fn tool(&self) -> Option<ToolId> {
        match self {
            Self::ToolMissing { tool }
            | Self::ToolNeedsAuth { tool }
            | Self::ToolOutdated { tool, .. } => Some(*tool),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    /// Dedupe key, e.g. `tool-missing:gh`.
    pub id: String,
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub note_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub snoozed_until_ms: Option<i64>,
}

impl Notification {
    pub fn new(
        id: impl Into<String>,
        kind: NotificationKind,
        title: impl Into<String>,
        body: impl Into<String>,
        now_ms: i64,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            body: body.into(),
            note_id: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            read: false,
            resolved: false,
            snoozed_until_ms: None,
        }
    }

    pub fn visible(&self, now_ms: i64) -> bool {
        !self.resolved && self.snoozed_until_ms.is_none_or(|until| now_ms >= until)
    }
}

#[derive(Clone, Debug, Default)]
pub struct NotificationCenter {
    items: Vec<Notification>,
    muted: HashSet<String>,
}

impl NotificationCenter {
    pub fn new(items: Vec<Notification>, muted: HashSet<String>) -> Self {
        let mut center = Self { items, muted };
        center
            .items
            .sort_by_key(|n| std::cmp::Reverse(n.updated_at_ms));
        center
    }

    pub fn muted(&self) -> &HashSet<String> {
        &self.muted
    }

    pub fn get(&self, id: &str) -> Option<&Notification> {
        self.items.iter().find(|n| n.id == id)
    }

    /// Inserts or refreshes. A resolved notification whose condition returns is reopened as
    /// unread; an existing visible one keeps its read state but takes the new text.
    /// Returns the stored notification when something changed (to persist it).
    pub fn upsert(&mut self, incoming: Notification) -> Option<Notification> {
        if self.muted.contains(&incoming.id) {
            return None;
        }
        if let Some(existing) = self.items.iter_mut().find(|n| n.id == incoming.id) {
            let reopened = existing.resolved;
            let changed = reopened
                || existing.title != incoming.title
                || existing.body != incoming.body
                || existing.kind != incoming.kind;
            if !changed {
                return None;
            }
            existing.kind = incoming.kind;
            existing.title = incoming.title;
            existing.body = incoming.body;
            existing.note_id = incoming.note_id;
            existing.updated_at_ms = incoming.updated_at_ms;
            if reopened {
                existing.resolved = false;
                existing.read = false;
                existing.snoozed_until_ms = None;
            }
            let stored = existing.clone();
            self.items
                .sort_by_key(|n| std::cmp::Reverse(n.updated_at_ms));
            return Some(stored);
        }
        self.items.insert(0, incoming.clone());
        Some(incoming)
    }

    /// Marks resolved (condition no longer holds, or the user dismissed it).
    pub fn resolve(&mut self, id: &str) -> Option<Notification> {
        let n = self.items.iter_mut().find(|n| n.id == id && !n.resolved)?;
        n.resolved = true;
        n.read = true;
        Some(n.clone())
    }

    pub fn snooze(&mut self, id: &str, until_ms: i64) -> Option<Notification> {
        let n = self.items.iter_mut().find(|n| n.id == id)?;
        n.snoozed_until_ms = Some(until_ms);
        n.read = true;
        Some(n.clone())
    }

    /// "Don't suggest again": resolves and remembers the key forever.
    pub fn mute(&mut self, id: &str) -> Option<Notification> {
        self.muted.insert(id.to_owned());
        self.resolve(id)
    }

    pub fn mark_all_read(&mut self, now_ms: i64) -> Vec<Notification> {
        self.items
            .iter_mut()
            .filter(|n| n.visible(now_ms) && !n.read)
            .map(|n| {
                n.read = true;
                n.clone()
            })
            .collect()
    }

    pub fn visible(&self, now_ms: i64) -> Vec<&Notification> {
        self.items.iter().filter(|n| n.visible(now_ms)).collect()
    }

    pub fn unread_count(&self, now_ms: i64) -> usize {
        self.items
            .iter()
            .filter(|n| n.visible(now_ms) && !n.read)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing(now: i64) -> Notification {
        Notification::new(
            "tool-missing:gh",
            NotificationKind::ToolMissing { tool: ToolId::Gh },
            "gh is not installed",
            "Used in 1 note",
            now,
        )
    }

    #[test]
    fn dedupes_reopens_after_resolve_and_respects_mute() {
        let mut center = NotificationCenter::default();
        assert!(center.upsert(missing(1)).is_some());
        assert!(
            center.upsert(missing(2)).is_none(),
            "identical content is a no-op"
        );
        assert_eq!(center.unread_count(3), 1);
        center.mark_all_read(3);
        assert_eq!(center.unread_count(3), 0);
        center.resolve("tool-missing:gh");
        assert!(center.visible(3).is_empty());
        assert!(center.upsert(missing(4)).is_some(), "condition returned");
        assert_eq!(center.unread_count(5), 1);
        center.mute("tool-missing:gh");
        assert!(center.upsert(missing(6)).is_none());
        assert!(center.visible(7).is_empty());
    }

    #[test]
    fn snoozed_items_hide_until_their_time() {
        let mut center = NotificationCenter::default();
        center.upsert(missing(1));
        center.snooze("tool-missing:gh", 100);
        assert!(center.visible(50).is_empty());
        assert_eq!(center.visible(100).len(), 1);
    }
}
