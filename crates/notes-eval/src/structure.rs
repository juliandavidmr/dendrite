use std::{collections::BTreeMap, ops::Range};

use notes_domain::{
    ChartKind, Expr, ExtractionRule, LayoutDirection, NoteId, SourceBinding, Suggestion,
    TableColumn, ViewPrimitive, ViewSpec, ViewSpecId,
};

use crate::{
    EvalValue, document::parse_document, extract::row, inline::prose_lines, number::smart_step,
};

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

fn fnv_view_id(id: &str) -> ViewSpecId {
    let view_id = id
        .bytes()
        .fold(0x6c62272e07bb014262b821756295c58d_u128, |hash, byte| {
            (hash ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013b)
        });
    ViewSpecId::from_u128(view_id)
}

fn slider_bounds(value: f64, step: f64) -> (f64, f64, f64) {
    let safe_step = if step.is_finite() && step > 0.0 {
        step
    } else {
        1.0
    };
    let min = if value >= 0.0 { 0.0 } else { value * 2.0 };
    let raw_max = (value * 2.0).max(value + safe_step * 10.0);
    let max = (raw_max / safe_step).ceil() * safe_step;
    let clamped_max = if max > min && max >= value {
        max
    } else {
        min + safe_step * 10.0
    };
    (min, clamped_max, safe_step)
}

/// Offer instant deterministic previews for checklists, PR lists, tables,
/// numeric simulators, and lists. Selection previews use that slice as source.
pub fn detect_suggestion_opportunities(
    note_id: NoteId,
    markdown: &str,
    selection: Option<Range<usize>>,
) -> Vec<Suggestion> {
    // Origin lines are found within the scanned text; shift them back into note lines.
    let base = selection
        .as_ref()
        .and_then(|range| markdown.get(..range.start))
        .map_or(0, |before| before.matches('\n').count());
    let mut suggestions = detect_in(note_id, markdown, selection);
    for suggestion in &mut suggestions {
        for line in &mut suggestion.origin_lines {
            *line += base;
        }
    }
    suggestions
}

/// Prose lines of `text` that parse as list rows of `kind`.
fn kind_lines(text: &str, kind: &str) -> Vec<usize> {
    prose_lines(text)
        .filter(|(_, _, line)| row(line).is_some_and(|(found, _)| found == kind))
        .map(|(line, _, _)| line)
        .collect()
}

fn sorted_lines(lines: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut lines: Vec<usize> = lines.collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// The whole table around its cells, header and separator rows included.
fn table_lines(text: &str, cells: impl Iterator<Item = usize>) -> Vec<usize> {
    let cells = sorted_lines(cells);
    let (Some(&first), Some(&last)) = (cells.first(), cells.last()) else {
        return cells;
    };
    let rows: Vec<&str> = text.lines().collect();
    let piped = |line: usize| rows.get(line).is_some_and(|row| row.contains('|'));
    let start = (0..first)
        .rev()
        .take_while(|&line| piped(line))
        .last()
        .unwrap_or(first);
    let end = (last + 1..rows.len())
        .take_while(|&line| piped(line))
        .last()
        .unwrap_or(last);
    (start..=end).collect()
}

fn detect_in(note_id: NoteId, markdown: &str, selection: Option<Range<usize>>) -> Vec<Suggestion> {
    let text = match &selection {
        Some(range) => match markdown.get(range.clone()) {
            Some(text) => text,
            None => return Vec::new(),
        },
        None => markdown,
    };
    let (counts, _) = shape(text);
    let source = selection.as_ref().map_or_else(
        || "note".into(),
        |range| format!("{}-{}", range.start, range.end),
    );
    let items = Expr::Var("items".into());
    let enough = |key| counts.get(key).is_some_and(|&count| count >= 3);

    if enough("checklist") {
        let id = format!("{}:{source}:checklist", note_id.0);
        return vec![Suggestion {
            id: id.clone(),
            label: "Show checklist".into(),
            description: "Preview a derived view without changing the note.".into(),
            source_selection: selection,
            origin_lines: kind_lines(text, "checklist"),
            view: ViewSpec {
                id: fnv_view_id(&id),
                source_note: note_id,
                label: "Show checklist".into(),
                pinned: false,
                referenced_notes: Vec::new(),
                extraction_rules: vec![ExtractionRule::LineItems {
                    pattern: String::new(),
                    fields: vec!["text".into(), "checked".into()],
                    output_var: "items".into(),
                }],
                drift_signature: compute_drift_signature(text),
                anchor_line: None,
                anchor_block: None,
                primitive: ViewPrimitive::Checklist { items },
                controls_state: BTreeMap::new(),
            },
        }];
    }

    if enough("pull-request") {
        let id = format!("{}:{source}:pull-request", note_id.0);
        let columns = vec![
            TableColumn {
                field: "pr".into(),
                label: "PR".into(),
            },
            TableColumn {
                field: "text".into(),
                label: "Item".into(),
            },
        ];
        return vec![Suggestion {
            id: id.clone(),
            label: "Order pull requests".into(),
            description: "Preview a derived view without changing the note.".into(),
            source_selection: selection,
            origin_lines: kind_lines(text, "pull-request"),
            view: ViewSpec {
                id: fnv_view_id(&id),
                source_note: note_id,
                label: "Order pull requests".into(),
                pinned: false,
                referenced_notes: Vec::new(),
                extraction_rules: vec![ExtractionRule::LineItems {
                    pattern: String::new(),
                    fields: vec!["pr".into(), "text".into()],
                    output_var: "items".into(),
                }],
                drift_signature: compute_drift_signature(text),
                anchor_line: None,
                anchor_block: None,
                primitive: ViewPrimitive::Table {
                    columns,
                    rows: items,
                    sort_by: Some("pr".into()),
                    descending: false,
                },
                controls_state: BTreeMap::new(),
            },
        }];
    }

    let model = parse_document(text);

    // Markdown tables: emit filterable table + bar chart over the first numeric column.
    if !model.table_cells.is_empty() {
        let mut headers = Vec::new();
        for cell in &model.table_cells {
            if !headers.contains(&cell.column_label) {
                headers.push(cell.column_label.clone());
            }
        }
        if !headers.is_empty() {
            let x_col = headers
                .iter()
                .find(|h| {
                    model
                        .table_cells
                        .iter()
                        .any(|c| &c.column_label == *h && c.number.is_none())
                })
                .unwrap_or(&headers[0])
                .clone();
            let y_col = headers
                .iter()
                .find(|h| {
                    model
                        .table_cells
                        .iter()
                        .any(|c| &c.column_label == *h && c.number.is_some())
                })
                .cloned();
            let mut children = vec![
                ViewPrimitive::FilterBar {
                    target_var: "rows".into(),
                    placeholder: "Filter rows...".into(),
                },
                ViewPrimitive::Table {
                    columns: headers
                        .iter()
                        .map(|h| TableColumn {
                            field: h.clone(),
                            label: h.clone(),
                        })
                        .collect(),
                    rows: Expr::Var("rows".into()),
                    sort_by: None,
                    descending: false,
                },
            ];
            let label = if let Some(y_field) = y_col {
                children.push(ViewPrimitive::SimpleChart {
                    kind: ChartKind::Bar,
                    title: format!("{y_field} by {x_col}"),
                    x_field: x_col,
                    y_field,
                    data: Expr::Var("rows".into()),
                });
                "Explore table & chart"
            } else {
                "Explore table"
            };
            let anchor_line = selection
                .is_none()
                .then(|| model.table_cells.iter().map(|c| c.line).max())
                .flatten();
            let id = format!("{}:{source}:table", note_id.0);
            return vec![Suggestion {
                id: id.clone(),
                label: label.into(),
                description: "Filter and visualize this table without changing the note.".into(),
                source_selection: selection,
                origin_lines: table_lines(text, model.table_cells.iter().map(|c| c.line)),
                view: ViewSpec {
                    id: fnv_view_id(&id),
                    source_note: note_id,
                    label: label.into(),
                    pinned: false,
                    referenced_notes: Vec::new(),
                    extraction_rules: vec![ExtractionRule::TableRows {
                        columns: headers,
                        output_var: "rows".into(),
                    }],
                    drift_signature: compute_drift_signature(text),
                    anchor_line,
                    anchor_block: None,
                    primitive: ViewPrimitive::Stack {
                        direction: LayoutDirection::Vertical,
                        children,
                    },
                    controls_state: BTreeMap::new(),
                },
            }];
        }
    }

    // Numeric key-value or literal assignment inputs: emit bound interactive simulator
    // (and a breakdown bar chart when there are 3+ numeric entries).
    if model.inputs.len() >= 2 {
        let mut out = Vec::new();
        let selected_inputs: Vec<_> = model.inputs.iter().take(4).collect();
        let mut children = Vec::with_capacity(selected_inputs.len() + 1);
        let mut sum_expr: Option<Expr> = None;
        let shared_currency = selected_inputs
            .first()
            .and_then(|i| i.format.currency)
            .filter(|c| {
                selected_inputs
                    .iter()
                    .all(|i| i.format.currency == Some(*c))
            })
            .map(String::from);
        for (idx, input) in selected_inputs.iter().enumerate() {
            let control_id = format!("input_{idx}");
            let (min, max, step) =
                slider_bounds(input.value, smart_step(input.value, input.format));
            children.push(ViewPrimitive::Slider {
                id: control_id.clone(),
                label: input.label.clone(),
                min,
                max,
                step,
                default_value: input.value.clamp(min, max),
                bind: Some(SourceBinding::Key(input.key.clone())),
            });
            let term = Expr::Control(control_id);
            sum_expr = Some(match sum_expr {
                Some(acc) => Expr::Add(Box::new(acc), Box::new(term)),
                None => term,
            });
        }
        if let Some(value) = sum_expr {
            children.push(ViewPrimitive::Metric {
                label: "Total".into(),
                value,
                unit: shared_currency.clone(),
            });
        }
        let anchor_line = selection
            .is_none()
            .then(|| selected_inputs.iter().map(|i| i.line).max())
            .flatten();
        let sim_id = format!("{}:{source}:simulator", note_id.0);
        out.push(Suggestion {
            id: sim_id.clone(),
            label: "Live simulator".into(),
            description: "Adjust numeric inputs interactively with live bindings to the note."
                .into(),
            source_selection: selection.clone(),
            origin_lines: sorted_lines(selected_inputs.iter().map(|i| i.line)),
            view: ViewSpec {
                id: fnv_view_id(&sim_id),
                source_note: note_id,
                label: "Live simulator".into(),
                pinned: false,
                referenced_notes: Vec::new(),
                extraction_rules: Vec::new(),
                drift_signature: compute_drift_signature(text),
                anchor_line,
                anchor_block: None,
                primitive: ViewPrimitive::Stack {
                    direction: LayoutDirection::Vertical,
                    children,
                },
                controls_state: BTreeMap::new(),
            },
        });
        if model.inputs.len() >= 3 {
            let chart_label = if shared_currency.is_some() {
                "Expense breakdown"
            } else {
                "Chart breakdown"
            };
            let chart_id = format!("{}:{source}:chart", note_id.0);
            out.push(Suggestion {
                id: chart_id.clone(),
                label: chart_label.into(),
                description: "Compare the numeric entries in this note as a bar chart.".into(),
                source_selection: selection,
                origin_lines: sorted_lines(model.inputs.iter().map(|i| i.line)),
                view: ViewSpec {
                    id: fnv_view_id(&chart_id),
                    source_note: note_id,
                    label: chart_label.into(),
                    pinned: false,
                    referenced_notes: Vec::new(),
                    extraction_rules: vec![ExtractionRule::KeyValueNumbers {
                        pattern: String::new(),
                        output_var: "items".into(),
                    }],
                    drift_signature: compute_drift_signature(text),
                    anchor_line,
                    anchor_block: None,
                    primitive: ViewPrimitive::SimpleChart {
                        kind: ChartKind::Bar,
                        title: chart_label.into(),
                        x_field: "key".into(),
                        y_field: "value".into(),
                        data: Expr::Var("items".into()),
                    },
                    controls_state: BTreeMap::new(),
                },
            });
        }
        return out;
    }

    if enough("list") {
        let id = format!("{}:{source}:list", note_id.0);
        return vec![Suggestion {
            id: id.clone(),
            label: "Show items in a table".into(),
            description: "Preview a derived view without changing the note.".into(),
            source_selection: selection,
            origin_lines: kind_lines(text, "list"),
            view: ViewSpec {
                id: fnv_view_id(&id),
                source_note: note_id,
                label: "Show items in a table".into(),
                pinned: false,
                referenced_notes: Vec::new(),
                extraction_rules: vec![ExtractionRule::LineItems {
                    pattern: String::new(),
                    fields: vec!["text".into()],
                    output_var: "items".into(),
                }],
                drift_signature: compute_drift_signature(text),
                anchor_line: None,
                anchor_block: None,
                primitive: ViewPrimitive::Table {
                    columns: vec![TableColumn {
                        field: "text".into(),
                        label: "Item".into(),
                    }],
                    rows: items,
                    sort_by: None,
                    descending: false,
                },
                controls_state: BTreeMap::new(),
            },
        }];
    }

    Vec::new()
}
