//! Pure navigation helpers: back/forward history and fuzzy matching for the quick switcher
//! and command palette.

use notes_domain::NoteId;

const HISTORY_LIMIT: usize = 100;

/// Browser-style note history (Cmd+[ / Cmd+]).
#[derive(Debug, Default)]
pub(super) struct NavHistory {
    back: Vec<NoteId>,
    forward: Vec<NoteId>,
}

impl NavHistory {
    /// Records a user-initiated move from `from` to `to`; clears the forward stack.
    pub fn visit(&mut self, from: Option<NoteId>, to: NoteId) {
        let Some(from) = from.filter(|from| *from != to) else {
            return;
        };
        if self.back.last() != Some(&from) {
            self.back.push(from);
            if self.back.len() > HISTORY_LIMIT {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    /// Pops the previous note that still `exists`, pushing `current` onto the forward stack.
    pub fn back(
        &mut self,
        current: Option<NoteId>,
        exists: impl Fn(NoteId) -> bool,
    ) -> Option<NoteId> {
        Self::step(&mut self.back, &mut self.forward, current, exists)
    }

    pub fn forward(
        &mut self,
        current: Option<NoteId>,
        exists: impl Fn(NoteId) -> bool,
    ) -> Option<NoteId> {
        Self::step(&mut self.forward, &mut self.back, current, exists)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Recently visited notes, most recent first, without duplicates.
    pub fn recent(&self, current: Option<NoteId>, limit: usize) -> Vec<NoteId> {
        let mut out = Vec::new();
        for id in self.back.iter().rev() {
            if Some(*id) != current && !out.contains(id) {
                out.push(*id);
                if out.len() == limit {
                    break;
                }
            }
        }
        out
    }

    pub fn forget(&mut self, id: NoteId) {
        self.back.retain(|entry| *entry != id);
        self.forward.retain(|entry| *entry != id);
    }

    fn step(
        from: &mut Vec<NoteId>,
        to: &mut Vec<NoteId>,
        current: Option<NoteId>,
        exists: impl Fn(NoteId) -> bool,
    ) -> Option<NoteId> {
        while let Some(candidate) = from.pop() {
            if Some(candidate) != current && exists(candidate) {
                if let Some(current) = current {
                    to.push(current);
                }
                return Some(candidate);
            }
        }
        None
    }
}

/// Subsequence fuzzy score (higher is better) in the spirit of Obsidian's quick switcher:
/// every query character must appear in order; consecutive runs, word starts and an early
/// first match score higher. Matching is case-insensitive. `None` means no match.
pub(super) fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if query.is_empty() {
        return Some(0);
    }
    let chars: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut score = 0i64;
    let mut qi = 0;
    let mut previous: Option<usize> = None;
    let mut first: Option<usize> = None;
    for (i, &c) in lower.iter().enumerate() {
        if qi == query.len() {
            break;
        }
        if c != query[qi] {
            continue;
        }
        first.get_or_insert(i);
        let word_start = i == 0
            || !chars[i - 1].is_alphanumeric()
            || (chars[i].is_uppercase() && chars[i - 1].is_lowercase());
        score += 1;
        if word_start {
            score += 8;
        }
        if previous.is_some_and(|p| p + 1 == i) {
            score += 6;
        }
        previous = Some(i);
        qi += 1;
    }
    if qi < query.len() {
        return None;
    }
    let first = first.unwrap_or(0) as i64;
    // Prefer early matches and shorter candidates on ties.
    Some(score * 100 - first * 3 - chars.len() as i64)
}

/// Ranks `items` by fuzzy score against `query`, keeping the original order for ties.
pub(super) fn rank<T>(
    query: &str,
    items: impl IntoIterator<Item = T>,
    text: impl Fn(&T) -> String,
) -> Vec<T> {
    let mut scored: Vec<(i64, usize, T)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            fuzzy_score(query, &text(&item)).map(|score| (score, index, item))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> NoteId {
        NoteId::from_u128(n)
    }

    #[test]
    fn back_and_forward_walk_history_like_a_browser() {
        let mut history = NavHistory::default();
        history.visit(Some(id(1)), id(2));
        history.visit(Some(id(2)), id(3));
        assert!(history.can_go_back());
        assert_eq!(history.back(Some(id(3)), |_| true), Some(id(2)));
        assert_eq!(history.back(Some(id(2)), |_| true), Some(id(1)));
        assert_eq!(history.back(Some(id(1)), |_| true), None);
        assert_eq!(history.forward(Some(id(1)), |_| true), Some(id(2)));
        // A new visit truncates the forward stack.
        history.visit(Some(id(2)), id(4));
        assert!(!history.can_go_forward());
        assert_eq!(history.back(Some(id(4)), |_| true), Some(id(2)));
    }

    #[test]
    fn history_skips_deleted_notes_and_self_visits() {
        let mut history = NavHistory::default();
        history.visit(None, id(1));
        history.visit(Some(id(1)), id(1));
        assert!(!history.can_go_back());
        history.visit(Some(id(1)), id(2));
        history.visit(Some(id(2)), id(3));
        assert_eq!(history.back(Some(id(3)), |n| n != id(2)), Some(id(1)));
        history.forget(id(3));
        assert!(!history.can_go_forward());
        assert_eq!(history.recent(None, 5), Vec::<NoteId>::new());
    }

    #[test]
    fn recent_lists_unique_notes_most_recent_first() {
        let mut history = NavHistory::default();
        history.visit(Some(id(1)), id(2));
        history.visit(Some(id(2)), id(1));
        history.visit(Some(id(1)), id(3));
        assert_eq!(history.recent(Some(id(3)), 5), vec![id(1), id(2)]);
    }

    #[test]
    fn fuzzy_prefers_word_starts_and_contiguous_matches() {
        assert!(fuzzy_score("xyz", "Meeting notes").is_none());
        assert!(fuzzy_score("", "anything").is_some());
        let names = [
            "Grocery list",
            "Meeting notes",
            "Monthly budget",
            "Notes on Mars",
        ];
        assert_eq!(rank("mn", names, |s| s.to_string())[0], "Meeting notes");
        assert_eq!(rank("notes", names, |s| s.to_string())[0], "Notes on Mars");
        assert_eq!(
            rank("budg", names, |s| s.to_string()),
            vec!["Monthly budget"]
        );
        assert_eq!(rank("GROC", names, |s| s.to_string()), vec!["Grocery list"]);
    }
}
