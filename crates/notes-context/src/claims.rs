//! Claims: what the author says about their content ("these PRs are ordered by stack").
//! Detection is a deterministic first pass; the user confirms or rejects each claim, and
//! confirmed claims are stored so they never need re-detection.

use serde::{Deserialize, Serialize};

use crate::entity::{BlockText, EntityRef};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimPredicate {
    OrderedByStack,
}

impl ClaimPredicate {
    pub fn describe(self) -> &'static str {
        match self {
            Self::OrderedByStack => "list ordered by stack",
        }
    }
}

/// One list item carrying an entity, plus the nested blocks that travel with it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ListItem {
    pub entity_key: String,
    /// Block indices: the item itself, then deeper-indented children.
    pub blocks: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    /// Stable across edits that keep the list's first entity: used to remember decisions.
    pub id: String,
    pub predicate: ClaimPredicate,
    /// Block whose prose stated the claim.
    pub source_block: usize,
    /// Block index range of the whole list.
    pub list_start: usize,
    pub list_end: usize,
    pub items: Vec<ListItem>,
}

impl Claim {
    pub fn keys(&self) -> Vec<String> {
        self.items.iter().map(|i| i.entity_key.clone()).collect()
    }
}

const STACK_WORDS: [&str; 5] = ["stack", "apilad", "apilan", "encadenad", "graphite"];
const NOT_STACK_ORDER: [&str; 7] = [
    "stack trace",
    "stacktrace",
    "tech stack",
    "full stack",
    "full-stack",
    "stack overflow",
    "stackoverflow",
];

/// True when `text` says a list follows stack order ("ordered by stack", "PRs del stack",
/// "stacked PRs", "apilados").
pub fn mentions_stack_order(text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut cleaned = lower.clone();
    for phrase in NOT_STACK_ORDER {
        cleaned = cleaned.replace(phrase, "");
    }
    STACK_WORDS.iter().any(|w| cleaned.contains(w))
}

#[allow(clippy::needless_range_loop, reason = "items look back at idx - 1")]
/// Finds lists of ≥2 PR items whose introduction (up to three blocks before the list, or the
/// list's own first line) states a stack order.
pub fn detect_claims(blocks: &[BlockText], entities: &[EntityRef]) -> Vec<Claim> {
    let mut claims = Vec::new();
    let mut i = 0;
    while i < blocks.len() {
        if !blocks[i].is_list {
            i += 1;
            continue;
        }
        let start = i;
        while i < blocks.len() && blocks[i].is_list {
            i += 1;
        }
        let end = i;
        let base_indent = blocks[start..end]
            .iter()
            .map(|b| b.indent)
            .min()
            .unwrap_or(0);
        let mut items: Vec<ListItem> = Vec::new();
        for idx in start..end {
            let block = &blocks[idx];
            if block.indent > base_indent {
                if let Some(last) = items.last_mut()
                    && last.blocks.last() == Some(&(idx - 1))
                {
                    last.blocks.push(idx);
                }
                continue;
            }
            // A PR listed twice can't have two positions: only its first item counts.
            if let Some(entity) = entities.iter().find(|e| e.block == idx)
                && !items.iter().any(|item| item.entity_key == entity.key)
            {
                items.push(ListItem {
                    entity_key: entity.key.clone(),
                    blocks: vec![idx],
                });
            }
        }
        if items.len() < 2 {
            continue;
        }
        let intro = (start.saturating_sub(3)..start)
            .rev()
            .find(|&b| !blocks[b].is_list && mentions_stack_order(&blocks[b].text));
        let source_block = intro.or_else(|| {
            // "PRs (stack order):" as the first item's own label.
            mentions_stack_order(&blocks[start].text)
                .then_some(start)
                .filter(|_| entities.iter().all(|e| e.block != start))
        });
        if let Some(source_block) = source_block {
            claims.push(Claim {
                id: format!("ordered_by_stack:{}", items[0].entity_key),
                predicate: ClaimPredicate::OrderedByStack,
                source_block,
                list_start: start,
                list_end: end,
                items,
            });
        }
    }
    claims
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::recognize;

    fn run(blocks: &[BlockText]) -> Vec<Claim> {
        detect_claims(blocks, &recognize(blocks, Some("a/b")))
    }

    #[test]
    fn detects_stack_claim_in_spanish_and_english() {
        let blocks = [
            BlockText::new("Lista de PRs ordenados por stack:"),
            BlockText::list("#3 tip", 0),
            BlockText::list("detalle del 3", 1),
            BlockText::list("#1 base", 0),
            BlockText::list("#2 middle", 0),
            BlockText::new("después"),
        ];
        let claims = run(&blocks);
        assert_eq!(claims.len(), 1);
        let claim = &claims[0];
        assert_eq!(claim.source_block, 0);
        assert_eq!((claim.list_start, claim.list_end), (1, 5));
        assert_eq!(claim.items[0].blocks, [1, 2]);
        assert_eq!(claim.keys(), ["gh-pr:a/b#3", "gh-pr:a/b#1", "gh-pr:a/b#2"]);
        assert_eq!(claim.id, "ordered_by_stack:gh-pr:a/b#3");

        let english = [
            BlockText::new("Stacked PRs"),
            BlockText::list("#1", 0),
            BlockText::list("#2", 0),
        ];
        assert_eq!(run(&english).len(), 1);
    }

    #[test]
    fn ignores_unrelated_stack_words_and_short_lists() {
        let trace = [
            BlockText::new("Stack trace below"),
            BlockText::list("#1", 0),
            BlockText::list("#2", 0),
        ];
        assert!(run(&trace).is_empty());
        let single = [BlockText::new("PRs por stack"), BlockText::list("#1", 0)];
        assert!(run(&single).is_empty());
        let plain = [
            BlockText::new("Some PRs"),
            BlockText::list("#1", 0),
            BlockText::list("#2", 0),
        ];
        assert!(run(&plain).is_empty());
    }
}
