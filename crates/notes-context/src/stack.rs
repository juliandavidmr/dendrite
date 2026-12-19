//! Stacked pull requests: a PR stacks on another when its base branch is the other's head.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::github::PrFacts;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StackInfo {
    /// 0-based stack, ordered by first appearance in the input.
    pub stack: usize,
    /// 1-based position from the bottom (closest to the trunk).
    pub position: usize,
    /// Length of the chain this PR belongs to.
    pub total: usize,
}

/// Groups PRs into stacks per repository. Branching stacks are linearized depth-first in
/// input order; positions are depth + 1 and `total` is the deepest chain from the same root.
pub fn compute_stacks(prs: &[PrFacts]) -> HashMap<String, StackInfo> {
    let n = prs.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for (i, pr) in prs.iter().enumerate() {
        if pr.base_ref.is_empty() {
            continue;
        }
        parent[i] = prs.iter().enumerate().position(|(j, other)| {
            j != i
                && other.repo.eq_ignore_ascii_case(&pr.repo)
                && !other.is_cross_repo
                && !other.head_ref.is_empty()
                && other.head_ref == pr.base_ref
        });
    }
    // Break cycles (A on B on A) by cutting the edge that closes the loop.
    for i in 0..n {
        let mut seen = vec![false; n];
        let mut cur = i;
        while let Some(p) = parent[cur] {
            if seen[p] {
                parent[cur] = None;
                break;
            }
            seen[cur] = true;
            cur = p;
        }
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, p) in parent.iter().enumerate() {
        if let Some(p) = p {
            children[*p].push(i);
        }
    }
    let mut out = HashMap::new();
    for (stack_index, root) in (0..n).filter(|&i| parent[i].is_none()).enumerate() {
        let mut members = Vec::new();
        let mut todo = vec![(root, 1usize)];
        while let Some((node, depth)) = todo.pop() {
            members.push((node, depth));
            for &child in children[node].iter().rev() {
                todo.push((child, depth + 1));
            }
        }
        let total = members.iter().map(|&(_, d)| d).max().unwrap_or(1);
        for (node, depth) in members {
            out.insert(
                prs[node].key(),
                StackInfo {
                    stack: stack_index,
                    position: depth,
                    total,
                },
            );
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackDirection {
    /// Base first (merge order).
    BottomUp,
    /// Tip first (how `gt log` prints a stack).
    TopDown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StackCheck {
    pub ordered: bool,
    pub direction: StackDirection,
    /// Entity keys in the order the list should have.
    pub target: Vec<String>,
}

/// Compares the list order of `keys` to stack order. Either direction counts as ordered;
/// when unordered, the target uses the direction the list already agrees with most.
/// Returns `None` until every key has stack info.
pub fn check_stack_order(
    keys: &[String],
    stacks: &HashMap<String, StackInfo>,
) -> Option<StackCheck> {
    let infos: Vec<StackInfo> = keys
        .iter()
        .map(|k| stacks.get(k).copied())
        .collect::<Option<_>>()?;
    if keys.len() < 2 {
        return None;
    }
    // Stacks keep the order in which they first appear in the list.
    let mut stack_rank: HashMap<usize, usize> = HashMap::new();
    for info in &infos {
        let next = stack_rank.len();
        stack_rank.entry(info.stack).or_insert(next);
    }
    let order_for = |direction: StackDirection| {
        let mut indexed: Vec<usize> = (0..keys.len()).collect();
        indexed.sort_by_key(|&i| {
            let info = infos[i];
            let pos = match direction {
                StackDirection::BottomUp => info.position as isize,
                StackDirection::TopDown => -(info.position as isize),
            };
            (stack_rank[&info.stack], pos, i)
        });
        indexed
    };
    let bottom_up = order_for(StackDirection::BottomUp);
    let top_down = order_for(StackDirection::TopDown);
    let identity: Vec<usize> = (0..keys.len()).collect();
    // Kendall agreement: how many pairs the current list already has in target order.
    let agreement = |target: &[usize]| {
        let rank: HashMap<usize, usize> = target.iter().enumerate().map(|(r, &i)| (i, r)).collect();
        let n = identity.len();
        (0..n)
            .flat_map(|a| (a + 1..n).map(move |b| (a, b)))
            .filter(|&(a, b)| rank[&a] < rank[&b])
            .count()
    };
    let (direction, target, ordered) = if bottom_up == identity {
        (StackDirection::BottomUp, bottom_up, true)
    } else if top_down == identity {
        (StackDirection::TopDown, top_down, true)
    } else if agreement(&top_down) > agreement(&bottom_up) {
        (StackDirection::TopDown, top_down, false)
    } else {
        (StackDirection::BottomUp, bottom_up, false)
    };
    Some(StackCheck {
        ordered,
        direction,
        target: target.into_iter().map(|i| keys[i].clone()).collect(),
    })
}

/// New block order for a list region. `segments` are the region's blocks in current order,
/// each tagged with the entity key it carries (`None` for blocks that stay in place).
/// Keyed segments are rewritten in `target` order; the rest keep their slots.
pub fn reorder_segments<T: Clone>(segments: &[(Option<String>, T)], target: &[String]) -> Vec<T> {
    let mut queue = target.iter();
    segments
        .iter()
        .map(|(key, item)| match key {
            None => item.clone(),
            Some(_) => {
                let wanted = queue.next().expect("target covers every keyed segment");
                segments
                    .iter()
                    .find(|(k, _)| k.as_deref() == Some(wanted.as_str()))
                    .map(|(_, item)| item.clone())
                    .expect("target keys come from segments")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{CheckState, PrState};

    fn pr(n: u64, base: &str, head: &str) -> PrFacts {
        PrFacts {
            repo: "a/b".into(),
            number: n,
            title: String::new(),
            url: String::new(),
            state: PrState::Open,
            is_draft: false,
            base_ref: base.into(),
            head_ref: head.into(),
            review: None,
            checks: CheckState::Unknown,
            mergeable: None,
            is_cross_repo: false,
            source: "test".into(),
        }
    }

    fn key(n: u64) -> String {
        format!("gh-pr:a/b#{n}")
    }

    #[test]
    fn computes_positions_for_a_three_pr_stack_and_a_loner() {
        let prs = [
            pr(3, "f2", "f3"),
            pr(1, "main", "f1"),
            pr(2, "f1", "f2"),
            pr(9, "main", "x"),
        ];
        let stacks = compute_stacks(&prs);
        assert_eq!(
            stacks[&key(1)],
            StackInfo {
                stack: 0,
                position: 1,
                total: 3
            }
        );
        assert_eq!(stacks[&key(2)].position, 2);
        assert_eq!(stacks[&key(3)].position, 3);
        assert_eq!(
            stacks[&key(9)],
            StackInfo {
                stack: 1,
                position: 1,
                total: 1
            }
        );
    }

    #[test]
    fn fork_heads_never_parent_a_stack() {
        // A fork PR whose head branch is literally `trunk`, and two PRs targeting `trunk`.
        let mut fork = pr(15005, "trunk", "trunk");
        fork.is_cross_repo = true;
        let stacks = compute_stacks(&[
            pr(15389, "trunk", "copilot/x"),
            fork,
            pr(9000, "trunk", "y"),
        ]);
        assert!(stacks.values().all(|s| s.total == 1), "{stacks:?}");
    }

    #[test]
    fn survives_cycles() {
        let stacks = compute_stacks(&[pr(1, "b", "a"), pr(2, "a", "b")]);
        assert_eq!(stacks.len(), 2);
    }

    #[test]
    fn detects_order_in_both_directions_and_picks_closest_target() {
        let prs = [pr(1, "main", "f1"), pr(2, "f1", "f2"), pr(3, "f2", "f3")];
        let stacks = compute_stacks(&prs);
        let check = |order: &[u64]| {
            let keys: Vec<String> = order.iter().map(|&n| key(n)).collect();
            check_stack_order(&keys, &stacks).unwrap()
        };
        assert!(check(&[1, 2, 3]).ordered);
        let down = check(&[3, 2, 1]);
        assert!(down.ordered && down.direction == StackDirection::TopDown);
        let messy = check(&[2, 1, 3]);
        assert!(!messy.ordered);
        assert_eq!(messy.target, [key(1), key(2), key(3)]);
        let mostly_down = check(&[3, 1, 2]);
        assert!(!mostly_down.ordered);
        assert_eq!(mostly_down.target, [key(3), key(2), key(1)]);
        assert!(check_stack_order(&[key(1), key(7)], &stacks).is_none());
    }

    #[test]
    fn reorders_keyed_segments_and_keeps_others_in_place() {
        let segments = vec![(Some(key(2)), "b2"), (None, "note"), (Some(key(1)), "b1")];
        assert_eq!(
            reorder_segments(&segments, &[key(1), key(2)]),
            ["b1", "note", "b2"]
        );
    }
}
