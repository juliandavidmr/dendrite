//! Decides whether a note edit is meaningful enough to re-run the AI engine.
//!
//! Edits that only touch whitespace, empty blocks, or bare list/heading markers
//! (deleting an empty paragraph, adding trailing spaces, focusing a block that
//! normalizes its text…) keep the same *content fingerprint*. For those, the
//! previous analysis is re-anchored to the new line positions instead of being
//! recomputed.

use notes_domain::ProactiveAnalysis;

/// Normalized, non-empty content lines paired with their line index in `markdown`.
fn content_lines(markdown: &str) -> Vec<(usize, String)> {
    let mut in_fence = false;
    markdown
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let fence = line.trim_start().starts_with("```");
            if in_fence && !fence {
                // Indentation inside code is meaningful (Python, YAML, runnable blocks).
                let code = line.trim_end();
                return (!code.is_empty()).then(|| (index, code.to_owned()));
            }
            if fence {
                in_fence = !in_fence;
            }
            let normalized = line.split_whitespace().collect::<Vec<_>>().join(" ");
            (!is_bare_marker(&normalized)).then_some((index, normalized))
        })
        .collect()
}

/// True for lines that carry no content of their own: empty lines, an empty
/// bullet/checklist/numbered item, an empty heading or quote, or a bare fence.
fn is_bare_marker(line: &str) -> bool {
    let mut rest = line.trim();
    loop {
        let before = rest;
        for marker in ["- [ ]", "- [x]", "- [X]", "-", "*", "+", ">"] {
            if let Some(stripped) = rest.strip_prefix(marker)
                && (stripped.is_empty() || stripped.starts_with(' '))
            {
                rest = stripped.trim_start();
            }
        }
        let hashes = rest.bytes().take_while(|b| *b == b'#').count();
        if hashes > 0 && (rest.len() == hashes || rest.as_bytes()[hashes] == b' ') {
            rest = rest[hashes..].trim_start();
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && rest[digits..].starts_with('.')
            && (rest.len() == digits + 1 || rest.as_bytes()[digits + 1] == b' ')
        {
            rest = rest[digits + 1..].trim_start();
        }
        if rest == before {
            break;
        }
    }
    rest.is_empty()
}

/// A whitespace- and empty-block-insensitive signature of the note's content.
pub(super) fn content_fingerprint(markdown: &str) -> String {
    content_lines(markdown)
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether going from `old` to `new` changes anything the AI engine would see.
pub(super) fn is_meaningful_change(old: &str, new: &str) -> bool {
    old != new && content_fingerprint(old) != content_fingerprint(new)
}

/// Re-anchors an analysis computed for `old` onto `new` when both have the same
/// content fingerprint. Returns `None` when the content actually changed.
pub(super) fn rebase_analysis(
    old: &str,
    new: &str,
    analysis: &ProactiveAnalysis,
) -> Option<ProactiveAnalysis> {
    if old == new {
        return Some(analysis.clone());
    }
    let old_lines = content_lines(old);
    let new_lines = content_lines(new);
    if old_lines.len() != new_lines.len()
        || old_lines
            .iter()
            .zip(&new_lines)
            .any(|((_, a), (_, b))| a != b)
    {
        return None;
    }
    let line_map: std::collections::HashMap<usize, usize> = old_lines
        .iter()
        .zip(&new_lines)
        .map(|((from, _), (to, _))| (*from, *to))
        .collect();
    let inline_calcs = analysis
        .inline_calcs
        .iter()
        .filter_map(|calc| {
            let mut calc = calc.clone();
            calc.line = *line_map.get(&calc.line)?;
            Some(calc)
        })
        .collect();
    let suggestions = analysis
        .suggestions
        .iter()
        .map(|suggestion| {
            let mut suggestion = suggestion.clone();
            suggestion.source_selection = suggestion
                .source_selection
                .as_ref()
                .and_then(|range| relocate_range(old, new, range.clone()));
            suggestion.origin_lines = suggestion
                .origin_lines
                .iter()
                .filter_map(|line| line_map.get(line).copied())
                .collect();
            suggestion
        })
        .collect();
    Some(ProactiveAnalysis {
        inline_calcs,
        suggestions,
    })
}

/// Finds the selected text of `old` in `new` when it appears exactly once.
fn relocate_range(
    old: &str,
    new: &str,
    range: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    let needle = old.get(range)?;
    if needle.trim().is_empty() {
        return None;
    }
    let mut hits = new.match_indices(needle);
    let (start, _) = hits.next()?;
    hits.next().is_none().then_some(start..start + needle.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use notes_domain::CompiledInlineCalc;

    fn calc(line: usize) -> CompiledInlineCalc {
        CompiledInlineCalc {
            line,
            kind: Default::default(),
            formula: "2 * 3".into(),
            display: "6".into(),
            value: Some(6.0),
            extraction_rules: Vec::new(),
            expr: None,
        }
    }

    #[test]
    fn whitespace_and_empty_blocks_are_not_meaningful() {
        let base = "# Budget\n\n- rent 500\n- food 200\n";
        assert!(!is_meaningful_change(
            base,
            "# Budget\n\n\n- rent 500  \n- food 200\n"
        ));
        assert!(!is_meaningful_change(
            base,
            "# Budget\n- rent 500\n-\n- food 200\n- [ ]\n"
        ));
        assert!(!is_meaningful_change(
            base,
            "#   Budget\n\n- rent   500\n- food 200\n#\n1.\n>\n"
        ));
        assert!(is_meaningful_change(
            base,
            "# Budget\n\n- rent 550\n- food 200\n"
        ));
        assert!(is_meaningful_change(base, "# Budget\n\n- rent 500\n"));
    }

    #[test]
    fn rebase_moves_calcs_to_their_new_lines() {
        let old = "Total\n\n2 * 3 =\n";
        let new = "\n\nTotal\n\n\n2 * 3 =   \n\n";
        let analysis = ProactiveAnalysis {
            inline_calcs: vec![calc(2)],
            suggestions: Vec::new(),
        };
        let rebased = rebase_analysis(old, new, &analysis).expect("same content");
        assert_eq!(rebased.inline_calcs[0].line, 5);
        assert!(rebase_analysis(old, "Total\n\n2 * 4 =\n", &analysis).is_none());
    }

    #[test]
    fn checking_a_task_or_reindenting_code_is_meaningful() {
        assert!(is_meaningful_change("- [ ] pay rent", "- [x] pay rent"));
        assert!(is_meaningful_change(
            "```python\nif x:\n    y()\n```",
            "```python\nif x:\ny()\n```"
        ));
        // Prose whitespace and trailing spaces in code stay cosmetic.
        assert!(!is_meaningful_change("a  b", "a b"));
        assert!(!is_meaningful_change(
            "```js\nx()\n```",
            "```js\nx()   \n```"
        ));
    }
}
