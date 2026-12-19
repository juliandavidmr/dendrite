use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use notes_domain::SourceBinding;

use crate::number::{NumberFormat, ParsedNumber, format_number, normalize_zero, parse_number};

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentInput {
    pub key: String,
    pub base_key: String,
    pub label: String,
    pub unit: Option<String>,
    pub line: usize,
    /// UTF-8 byte span of the numeric token (after any `$`, `€`, or `£` prefix).
    pub range: Range<usize>,
    pub value: f64,
    pub format: NumberFormat,
    pub row: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableCellSpan {
    pub row_key: String,
    pub row_label: String,
    pub column_key: String,
    pub column_label: String,
    pub line: usize,
    /// UTF-8 byte span of the trimmed cell value (or numeric span when numeric).
    pub range: Range<usize>,
    pub text: String,
    pub number: Option<ParsedNumber>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChecklistSpan {
    pub index: usize,
    pub line: usize,
    pub text: String,
    pub checked: bool,
    /// UTF-8 byte span covering the single character inside `[ ]` / `[x]`.
    pub marker_range: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentModel {
    pub inputs: Vec<DocumentInput>,
    pub blocked_keys: HashSet<String>,
    pub table_cells: Vec<TableCellSpan>,
    pub checklist_items: Vec<ChecklistSpan>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DocumentEdit {
    SetNumber {
        key: String,
        value: f64,
    },
    SetTableCellNumber {
        row_key: String,
        column: String,
        value: f64,
    },
    SetTableCellText {
        row_key: String,
        column: String,
        value: String,
    },
    SetChecklist {
        index: usize,
        checked: bool,
    },
}

pub fn normalize_key(label: &str) -> String {
    label
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Splits a trailing balanced parenthetical unit suffix such as `"Harina (kg)"`
/// into `("Harina", Some("kg"))`.
pub fn split_label_unit(label: &str) -> (&str, Option<&str>) {
    let trimmed = label.trim();
    if let Some(without_close) = trimmed.strip_suffix(')')
        && let Some(open) = without_close.rfind('(')
    {
        let base = without_close[..open].trim_end();
        let unit = without_close[open + 1..].trim();
        if !base.is_empty() && !unit.is_empty() && !unit.contains('(') && !unit.contains(')') {
            return (base, Some(unit));
        }
    }
    (trimmed, None)
}

pub fn normalize_base_key(label: &str) -> String {
    let (base, _) = split_label_unit(label);
    normalize_key(base)
}

pub(crate) fn valid_label(label: &str) -> bool {
    let trimmed = label.trim();
    if trimmed.is_empty() || !trimmed.chars().any(char::is_alphabetic) {
        return false;
    }
    let mut depth = 0i32;
    for c in trimmed.chars() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            c if c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '%' | '/') => {}
            _ => return false,
        }
    }
    depth == 0
}

fn list_content(text: &str) -> &str {
    ["- ", "* ", "+ "]
        .into_iter()
        .find_map(|marker| text.strip_prefix(marker))
        .unwrap_or(text)
        .trim_start()
}

fn ordered_list_content(text: &str) -> &str {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some(body) = text[digits..].strip_prefix(['.', ')'])
        && body.starts_with([' ', '\t'])
    {
        return body.trim_start();
    }
    text
}

fn table_cells_with_ranges(raw: &str, line_start: usize) -> Vec<(&str, Range<usize>)> {
    let trimmed_right = raw.trim_end_matches(['\r', '\n']);
    let leading_ws = trimmed_right.len() - trimmed_right.trim_start().len();
    let content = trimmed_right[leading_ws..].trim_end();
    let start_offset = if content.starts_with('|') { 1 } else { 0 };
    let end_offset = if content.ends_with('|') && content.len() > start_offset {
        content.len() - 1
    } else {
        content.len()
    };
    let slice = &content[start_offset..end_offset];
    let base = line_start + leading_ws + start_offset;
    let mut out = Vec::new();
    let mut seg_start = 0;
    for part in slice.split('|') {
        let trim_left = part.len() - part.trim_start().len();
        let trimmed = part.trim();
        let byte_start = base + seg_start + trim_left;
        let byte_end = byte_start + trimmed.len();
        out.push((trimmed, byte_start..byte_end));
        seg_start += part.len() + 1;
    }
    out
}

fn is_separator_row(cells: &[(&str, Range<usize>)]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|(text, _)| {
            let stripped = text.trim_matches(':');
            !stripped.is_empty() && stripped.bytes().all(|b| b == b'-')
        })
}

pub fn parse_document(source: &str) -> DocumentModel {
    let mut inputs = Vec::new();
    let mut key_counts: HashMap<String, usize> = HashMap::new();
    let mut base_key_counts: HashMap<String, usize> = HashMap::new();
    let mut table_cells = Vec::new();
    let mut checklist_items = Vec::new();
    let mut assignments: Option<HashMap<Range<usize>, Option<f64>>> = None;

    let lines: Vec<(usize, usize, &str)> = source
        .split_inclusive('\n')
        .scan(0usize, |offset, raw| {
            let start = *offset;
            *offset += raw.len();
            Some((start, raw))
        })
        .enumerate()
        .map(|(line_idx, (start, raw))| (line_idx, start, raw))
        .collect();

    let mut fence: Option<(u8, usize, usize)> = None;
    let mut html_code: Option<&'static str> = None;
    let mut table_headers: Option<Vec<String>> = None;
    let mut last_table_line: Option<usize> = None;

    let mut idx = 0;
    while idx < lines.len() {
        let (line_idx, start, raw) = lines[idx];
        let indent = &raw[..raw.len() - raw.trim_start_matches([' ', '\t']).len()];
        let trimmed = raw.trim();
        let text = list_content(trimmed);

        if html_code.is_some() || (fence.is_none() && text.starts_with('<')) {
            let lower = text.to_ascii_lowercase();
            if let Some(end) = html_code {
                if lower.contains(end) {
                    html_code = None;
                }
                table_headers = None;
                idx += 1;
                continue;
            }
            if let Some((_, end)) =
                [("<pre", "</pre>"), ("<code", "</code>")]
                    .into_iter()
                    .find(|(tag, _)| {
                        lower
                            .strip_prefix(tag)
                            .is_some_and(|rest| rest.starts_with(['>', ' ', '\t']))
                    })
            {
                html_code = (!lower.contains(end)).then_some(end);
                table_headers = None;
                idx += 1;
                continue;
            }
        }

        let fence_text = ordered_list_content(text);
        if let Some(marker @ (b'`' | b'~')) = fence_text.bytes().next() {
            let width = fence_text
                .bytes()
                .take_while(|byte| *byte == marker)
                .count();
            if width >= 3 && !indent.contains('\t') {
                match fence {
                    None if indent.len() < 4 => {
                        fence = Some((marker, width, trimmed.len() - fence_text.len() + 3));
                    }
                    Some((open, count, max_indent))
                        if open == marker
                            && width >= count
                            && indent.len() <= max_indent
                            && fence_text == trimmed
                            && fence_text[width..].is_empty() =>
                    {
                        fence = None;
                    }
                    _ => {}
                }
                table_headers = None;
                idx += 1;
                continue;
            }
        }

        if fence.is_some() || indent.len() >= 4 || indent.contains('\t') {
            table_headers = None;
            idx += 1;
            continue;
        }

        // Markdown tables
        if let Some(headers) = table_headers.as_ref() {
            if last_table_line == Some(line_idx.saturating_sub(1)) && trimmed.contains('|') {
                let row_cells = table_cells_with_ranges(raw, start);
                if row_cells.len() == headers.len() && !row_cells.is_empty() {
                    let row_label = row_cells[0].0.to_owned();
                    let row_key = normalize_key(&row_label);
                    for ((cell_text, range), col_label) in
                        row_cells.into_iter().zip(headers.iter())
                    {
                        let parsed = parse_number(cell_text);
                        let (span, number) = if let Some(p) = parsed {
                            let currency_prefix = p.format.currency.map_or(0, char::len_utf8);
                            (range.start + currency_prefix..range.end, Some(p))
                        } else {
                            (range, None)
                        };
                        table_cells.push(TableCellSpan {
                            row_key: row_key.clone(),
                            row_label: row_label.clone(),
                            column_key: normalize_key(col_label),
                            column_label: col_label.clone(),
                            line: line_idx,
                            range: span,
                            text: cell_text.to_owned(),
                            number,
                        });
                    }
                    last_table_line = Some(line_idx);
                    idx += 1;
                    continue;
                }
            }
            table_headers = None;
        }

        if trimmed.contains('|') && idx + 1 < lines.len() {
            let next_raw = lines[idx + 1].2;
            if next_raw.trim().contains('|') {
                let header_cells = table_cells_with_ranges(raw, start);
                let sep_cells = table_cells_with_ranges(next_raw, lines[idx + 1].1);
                if header_cells.len() == sep_cells.len() && is_separator_row(&sep_cells) {
                    table_headers = Some(
                        header_cells
                            .into_iter()
                            .map(|(label, _)| label.to_owned())
                            .collect(),
                    );
                    last_table_line = Some(line_idx + 1);
                    idx += 2;
                    continue;
                }
            }
        }

        // Checklists (`- [ ] task`, `* [x] task`, `+ [X] task`)
        let item_text = list_content(trimmed);
        if let Some((checked, after_marker)) = item_text
            .strip_prefix("[ ] ")
            .map(|rest| (false, rest))
            .or_else(|| item_text.strip_prefix("[x] ").map(|rest| (true, rest)))
            .or_else(|| item_text.strip_prefix("[X] ").map(|rest| (true, rest)))
            && !after_marker.trim().is_empty()
        {
            let marker_byte = start + (item_text.as_ptr() as usize - raw.as_ptr() as usize) + 1;
            let index = checklist_items.len();
            checklist_items.push(ChecklistSpan {
                index,
                line: line_idx,
                text: after_marker.trim().to_owned(),
                checked,
                marker_range: marker_byte..marker_byte + 1,
            });
            idx += 1;
            continue;
        }

        // Key: value and variable = value inputs
        let Some(separator) = text.find([':', '=']) else {
            idx += 1;
            continue;
        };
        let label = text[..separator].trim_end();
        if !valid_label(label) {
            idx += 1;
            continue;
        }
        let normalized = normalize_key(label);
        if normalized.is_empty() {
            idx += 1;
            continue;
        }
        let (base_label, unit) = split_label_unit(label);
        let base_key = normalize_key(base_label);
        *key_counts.entry(normalized.clone()).or_insert(0) += 1;
        *base_key_counts.entry(base_key.clone()).or_insert(0) += 1;

        let rhs = text[separator + 1..].trim();
        let Some(parsed) = parse_number(rhs) else {
            idx += 1;
            continue;
        };
        let currency_len = parsed.format.currency.map_or(0, char::len_utf8);
        let token = &rhs[currency_len..];
        let begin = start + (token.as_ptr() as usize - raw.as_ptr() as usize);
        let range = begin..begin + token.len();
        let rhs_begin = begin - currency_len;

        if text.as_bytes()[separator] == b'=' {
            let is_literal_assignment = assignments
                .get_or_insert_with(|| {
                    crate::inline::annotate(source)
                        .into_iter()
                        .map(|annotation| (annotation.source_bytes, annotation.value))
                        .collect()
                })
                .get(&(rhs_begin..range.end))
                .is_some_and(|result| {
                    result.is_some_and(|val| (val - parsed.value).abs() <= 1e-12)
                });
            if !is_literal_assignment {
                idx += 1;
                continue;
            }
        }

        inputs.push(DocumentInput {
            key: normalized,
            base_key,
            label: label.to_owned(),
            unit: unit.map(str::to_owned),
            line: line_idx,
            range,
            value: parsed.value,
            format: parsed.format,
            row: raw.to_owned(),
        });
        idx += 1;
    }

    inputs.retain(|input| key_counts.get(&input.key).copied() == Some(1));
    let mut blocked_keys: HashSet<String> = key_counts
        .into_iter()
        .filter_map(|(k, count)| (count > 1).then_some(k))
        .collect();
    for (base, count) in base_key_counts {
        if count > 1 {
            blocked_keys.insert(base);
        }
    }

    DocumentModel {
        inputs,
        blocked_keys,
        table_cells,
        checklist_items,
    }
}

impl DocumentModel {
    pub fn find_input_by_key(&self, raw_key: &str) -> Option<&DocumentInput> {
        let exact = normalize_key(raw_key);
        let base = normalize_base_key(raw_key);
        if self.blocked_keys.contains(&exact) {
            return None;
        }
        if let Some(found) = self.inputs.iter().find(|input| input.key == exact) {
            return Some(found);
        }
        if self.blocked_keys.contains(&base) {
            return None;
        }
        let mut matches = self
            .inputs
            .iter()
            .filter(|input| input.base_key == exact || input.base_key == base);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    pub fn match_binding(
        &self,
        bind: Option<&SourceBinding>,
        id: &str,
        label: &str,
    ) -> Option<&DocumentInput> {
        if let Some(binding) = bind {
            return match binding {
                SourceBinding::Key(key) | SourceBinding::BlockValue { key, .. } => {
                    self.find_input_by_key(key)
                }
                _ => None,
            };
        }
        let (id_key, label_key) = (normalize_key(id), normalize_key(label));
        let (id_base, label_base) = (normalize_base_key(id), normalize_base_key(label));
        if self.blocked_keys.contains(&id_key) || self.blocked_keys.contains(&label_key) {
            return None;
        }
        let mut exact_candidates = self
            .inputs
            .iter()
            .filter(|input| input.key == id_key || input.key == label_key);
        if let Some(first) = exact_candidates.next() {
            return exact_candidates.next().is_none().then_some(first);
        }
        if self.blocked_keys.contains(&id_base) || self.blocked_keys.contains(&label_base) {
            return None;
        }
        let mut base_candidates = self.inputs.iter().filter(|input| {
            input.base_key == id_key
                || input.base_key == label_key
                || input.base_key == id_base
                || input.base_key == label_base
        });
        let first = base_candidates.next()?;
        base_candidates.next().is_none().then_some(first)
    }

    pub fn match_table_cell(&self, row_key: &str, column: &str) -> Option<&TableCellSpan> {
        let rk = normalize_key(row_key);
        let ck = normalize_key(column);
        let mut matches = self
            .table_cells
            .iter()
            .filter(|cell| cell.row_key == rk && cell.column_key == ck);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    pub fn match_checklist(&self, index: usize) -> Option<&ChecklistSpan> {
        self.checklist_items
            .iter()
            .find(|item| item.index == index)
    }
}

pub fn apply_document_edits(source: &str, edits: &[DocumentEdit]) -> Option<String> {
    if edits.is_empty() {
        return Some(source.to_owned());
    }
    let current = parse_document(source);
    let mut patches: Vec<(Range<usize>, String)> = Vec::with_capacity(edits.len());

    for edit in edits {
        match edit {
            DocumentEdit::SetNumber { key, value } => {
                let value = normalize_zero(*value);
                if !value.is_finite() {
                    return None;
                }
                let input = current.find_input_by_key(key)?;
                let replacement = if value.to_bits() == normalize_zero(input.value).to_bits() {
                    source[input.range.clone()].to_owned()
                } else {
                    format_number(value, input.format)
                };
                patches.push((input.range.clone(), replacement));
            }
            DocumentEdit::SetTableCellNumber {
                row_key,
                column,
                value,
            } => {
                let value = normalize_zero(*value);
                if !value.is_finite() {
                    return None;
                }
                let cell = current.match_table_cell(row_key, column)?;
                let parsed = cell.number?;
                let replacement = if value.to_bits() == normalize_zero(parsed.value).to_bits() {
                    source[cell.range.clone()].to_owned()
                } else {
                    format_number(value, parsed.format)
                };
                patches.push((cell.range.clone(), replacement));
            }
            DocumentEdit::SetTableCellText {
                row_key,
                column,
                value,
            } => {
                if value.contains('|') || value.contains('\n') || value.contains('\r') {
                    return None;
                }
                let cell = current.match_table_cell(row_key, column)?;
                let range = if let Some(parsed) = cell.number {
                    let currency_len = parsed.format.currency.map_or(0, char::len_utf8);
                    cell.range.start.saturating_sub(currency_len)..cell.range.end
                } else {
                    cell.range.clone()
                };
                patches.push((range, value.clone()));
            }
            DocumentEdit::SetChecklist { index, checked } => {
                let item = current.match_checklist(*index)?;
                let replacement = if *checked { "x" } else { " " }.to_owned();
                patches.push((item.marker_range.clone(), replacement));
            }
        }
    }

    patches.sort_unstable_by_key(|(range, _)| range.start);
    let mut end = 0;
    let mut updated = String::with_capacity(source.len());
    for (range, replacement) in patches {
        if range.start < end || range.end > source.len() {
            return None;
        }
        updated.push_str(&source[end..range.start]);
        updated.push_str(&replacement);
        end = range.end;
    }
    updated.push_str(&source[end..]);

    let verified = parse_document(&updated);
    for edit in edits {
        let ok = match edit {
            DocumentEdit::SetNumber { key, value } => verified
                .find_input_by_key(key)
                .is_some_and(|input| {
                    normalize_zero(input.value).to_bits() == normalize_zero(*value).to_bits()
                }),
            DocumentEdit::SetTableCellNumber {
                row_key,
                column,
                value,
            } => verified
                .match_table_cell(row_key, column)
                .and_then(|cell| cell.number)
                .is_some_and(|parsed| {
                    normalize_zero(parsed.value).to_bits() == normalize_zero(*value).to_bits()
                }),
            DocumentEdit::SetTableCellText {
                row_key,
                column,
                value,
            } => verified
                .match_table_cell(row_key, column)
                .is_some_and(|cell| cell.text == value.trim()),
            DocumentEdit::SetChecklist { index, checked } => verified
                .match_checklist(*index)
                .is_some_and(|item| item.checked == *checked),
        };
        if !ok {
            return None;
        }
    }

    Some(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_currency_thousands_and_parenthetical_unit_labels() {
        let finance = "- Arriendo: $820.000\n- Alimentación: $500.000\n- Servicios: $250.000\n";
        let model = parse_document(finance);
        assert_eq!(model.inputs.len(), 3);
        assert_eq!(model.inputs[0].key, "arriendo");
        assert_eq!(model.inputs[0].value, 820_000.0);
        assert_eq!(&finance[model.inputs[0].range.clone()], "820.000");

        let updated = apply_document_edits(
            finance,
            &[DocumentEdit::SetNumber {
                key: "arriendo".into(),
                value: 750_000.0,
            }],
        )
        .unwrap();
        assert!(updated.contains("- Arriendo: $750.000\n"));

        let pizza = "Harina (kg): 1.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\nHarina por porción = 1.2 / Porciones\n";
        let pizza_model = parse_document(pizza);
        let keys: Vec<_> = pizza_model.inputs.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["harina (kg)", "hidratación", "sal (g)", "porciones"]);
        assert_eq!(pizza_model.inputs[0].base_key, "harina");
        assert_eq!(pizza_model.inputs[0].unit.as_deref(), Some("kg"));
        assert!(
            pizza_model
                .match_binding(None, "flour", "Harina")
                .is_some_and(|i| i.value == 1.2)
        );
        assert!(
            pizza_model
                .match_binding(Some(&SourceBinding::Key("sal".into())), "s", "Salt")
                .is_some_and(|i| i.value == 24.0)
        );
    }

    #[test]
    fn edits_table_cells_and_checklists_safely() {
        let md = "| Area | Budget | Status |\n| --- | --- | --- |\n| Infra | 4500 | Active |\n- [ ] Ship v1\n- [x] Write docs\n";
        let model = parse_document(md);
        assert_eq!(model.checklist_items.len(), 2);
        assert!(!model.checklist_items[0].checked);
        assert!(model.checklist_items[1].checked);
        assert_eq!(
            model
                .match_table_cell("infra", "budget")
                .unwrap()
                .number
                .unwrap()
                .value,
            4500.0
        );
        let updated = apply_document_edits(
            md,
            &[
                DocumentEdit::SetTableCellNumber {
                    row_key: "infra".into(),
                    column: "budget".into(),
                    value: 5200.0,
                },
                DocumentEdit::SetTableCellText {
                    row_key: "infra".into(),
                    column: "status".into(),
                    value: "Done".into(),
                },
                DocumentEdit::SetChecklist {
                    index: 0,
                    checked: true,
                },
            ],
        )
        .unwrap();
        assert!(updated.contains("| Infra | 5200 | Done |"));
        assert!(updated.contains("- [x] Ship v1"));
        assert!(
            apply_document_edits(
                md,
                &[DocumentEdit::SetTableCellText {
                    row_key: "infra".into(),
                    column: "status".into(),
                    value: "bad|pipe".into(),
                }]
            )
            .is_none()
        );
    }
}
