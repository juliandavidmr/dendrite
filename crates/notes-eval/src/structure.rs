use std::{collections::BTreeMap, ops::Range};

use notes_domain::{
    Expr, ExtractionRule, NoteId, Suggestion, TableColumn, ViewPrimitive, ViewSpec, ViewSpecId,
};

use crate::{EvalValue, extract::row, inline::prose_lines};

type Counts = BTreeMap<String, usize>;

fn shape(markdown: &str) -> (Counts, Counts) {
    let mut counts = Counts::new();
    let mut keys = Counts::new();
    for (_, _, line) in prose_lines(markdown) {
        if let Some((kind, fields)) = row(line) {
            *counts.entry(kind.into()).or_default() += 1;
            if let Some(EvalValue::Text(key)) = fields.get("key") {
                *keys.entry(key.to_lowercase()).or_default() += 1;
            }
        } else if line.contains('|') {
            *counts.entry("table".into()).or_default() += 1;
        } else {
            *counts.entry("prose".into()).or_default() += 1;
        }
    }
    (counts, keys)
}

fn format_signature(counts: &Counts, keys: &Counts) -> String {
    let mut signature = String::from("v1\n");
    for (key, count) in counts {
        signature.push_str(&format!("{count}\t{key}\n"));
    }
    for (key, count) in keys {
        signature.push_str(&format!("{count}\tkey:{key}\n"));
    }
    signature
}

/// Versioned structural histogram; changing values alone doesn't change it.
pub fn compute_drift_signature(markdown: &str) -> String {
    let (counts, keys) = shape(markdown);
    format_signature(&counts, &keys)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriftReport {
    pub drifted: bool,
    pub current_signature: String,
    pub lost_structured_lines: usize,
    pub lost_keys: usize,
}

pub fn detect_drift(expected_signature: &str, markdown: &str) -> DriftReport {
    let (current, keys) = shape(markdown);
    let current_signature = format_signature(&current, &keys);
    let mut report = DriftReport {
        drifted: false,
        current_signature,
        lost_structured_lines: 0,
        lost_keys: 0,
    };
    let mut lines = expected_signature.lines();
    if lines.next() != Some("v1") {
        report.drifted = !expected_signature.is_empty();
        return report;
    }

    let mut structured = 0usize;
    let mut expected_keys = 0usize;
    let mut expected_prose = 0;
    for entry in lines {
        let Some((count, key)) = entry.split_once('\t') else {
            report.drifted = true;
            continue;
        };
        let Ok(count) = count.parse::<usize>() else {
            report.drifted = true;
            continue;
        };
        if let Some(key) = key.strip_prefix("key:") {
            expected_keys = expected_keys.saturating_add(1);
            report.lost_keys += usize::from(!keys.contains_key(key));
        } else if key != "prose" {
            structured = structured.saturating_add(count);
            report.lost_structured_lines = report
                .lost_structured_lines
                .saturating_add(count.saturating_sub(*current.get(key).unwrap_or(&0)));
        } else {
            expected_prose = count;
        }
    }
    let current_prose = current.get("prose").copied().unwrap_or(0);
    let current_structured = current
        .iter()
        .filter(|(key, _)| key.as_str() != "prose")
        .map(|(_, count)| count)
        .sum::<usize>();
    report.drifted |= report.lost_structured_lines > structured / 2
        || report.lost_keys > expected_keys / 2
        || (structured == 0 && expected_prose > 0 && current_structured > current_prose);
    report
}

/// Offer one local preview. When a suggestion comes from a selection, use that
/// slice as the source text for its first evaluation.
pub fn detect_suggestion_opportunities(
    note_id: NoteId,
    markdown: &str,
    selection: Option<Range<usize>>,
) -> Vec<Suggestion> {
    let text = match &selection {
        Some(range) => match markdown.get(range.clone()) {
            Some(text) => text,
            None => return Vec::new(),
        },
        None => markdown,
    };
    let (counts, _) = shape(text);
    let items = Expr::Var("items".into());
    let enough = |key| counts.get(key).is_some_and(|&count| count >= 3);
    let (kind, label, fields, primitive) = if enough("checklist") {
        (
            "checklist",
            "Show checklist",
            vec!["text", "checked"],
            ViewPrimitive::Checklist { items },
        )
    } else {
        let (kind, label, columns, sort_field) = if enough("pull-request") {
            (
                "pull-request",
                "Order pull requests",
                vec![("pr", "PR"), ("text", "Item")],
                Some("pr"),
            )
        } else if enough("number") {
            (
                "number",
                "Organize amounts",
                vec![("key", "Item"), ("value", "Amount")],
                None,
            )
        } else if enough("list") {
            (
                "list",
                "Show items in a table",
                vec![("text", "Item")],
                None,
            )
        } else {
            return Vec::new();
        };
        let fields = columns.iter().map(|(field, _)| *field).collect();
        let columns = columns
            .into_iter()
            .map(|(field, label)| TableColumn {
                field: field.into(),
                label: label.into(),
            })
            .collect();
        let primitive = ViewPrimitive::Table {
            columns,
            rows: items,
            sort_by: sort_field.map(str::to_owned),
            descending: false,
        };
        (kind, label, fields, primitive)
    };
    let source = selection.as_ref().map_or_else(
        || "note".into(),
        |range| format!("{}-{}", range.start, range.end),
    );
    let id = format!("{}:{source}:{kind}", note_id.0);
    let view_id = id
        .bytes()
        .fold(0x6c62272e07bb014262b821756295c58d_u128, |hash, byte| {
            (hash ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013b)
        });
    vec![Suggestion {
        id,
        label: label.into(),
        description: "Preview a derived view without changing the note.".into(),
        source_selection: selection,
        view: ViewSpec {
            id: ViewSpecId::from_u128(view_id),
            source_note: note_id,
            label: label.into(),
            pinned: false,
            referenced_notes: Vec::new(),
            extraction_rules: vec![ExtractionRule::LineItems {
                pattern: String::new(),
                fields: fields.into_iter().map(str::to_owned).collect(),
                output_var: "items".into(),
            }],
            drift_signature: compute_drift_signature(text),
            anchor_line: None,
            primitive,
            controls_state: BTreeMap::new(),
        },
    }]
}
