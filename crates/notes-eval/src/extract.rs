use std::collections::BTreeMap;

use notes_domain::ExtractionRule;

use crate::{
    EvalValue,
    document::{parse_document, valid_label},
    inline::{list_content, prose_lines},
    number::parse_number,
};

type Fields = BTreeMap<String, EvalValue>;

/// Match literal prefixes or templates such as "{key}: {value}".
/// An empty pattern uses the default Markdown row recognizer.
pub fn extract_vars(markdown: &str, rules: &[ExtractionRule]) -> Fields {
    rules
        .iter()
        .map(|rule| match rule {
            ExtractionRule::KeyValueNumbers {
                pattern,
                output_var,
            } => {
                let fields = prose_lines(markdown)
                    .filter_map(|(_, _, line)| {
                        let raw_line = line;
                        let stripped = list_content(line);
                        if pattern.contains('{') {
                            let mut captures = capture(pattern, stripped)
                                .or_else(|| capture(pattern, raw_line))?;
                            let EvalValue::Text(key) = captures.remove("key")? else {
                                return None;
                            };
                            Some((
                                key,
                                EvalValue::Number(captures.remove("value")?.as_number().ok()?),
                            ))
                        } else {
                            if !raw_line.starts_with(pattern) && !stripped.starts_with(pattern) {
                                return None;
                            }
                            let (key, value) = key_value(stripped).or_else(|| {
                                key_value(raw_line.strip_prefix(pattern).unwrap_or(stripped))
                            })?;
                            Some((key.to_owned(), EvalValue::Number(value)))
                        }
                    })
                    .collect();
                (output_var.clone(), EvalValue::Record(fields))
            }
            ExtractionRule::LineItems {
                pattern,
                fields,
                output_var,
            } => {
                let rows = prose_lines(markdown)
                    .filter_map(|(_, _, line)| {
                        let fields = if pattern.contains('{') {
                            capture(pattern, list_content(line))
                                .or_else(|| capture(pattern, line))?
                        } else {
                            if !line.starts_with(pattern)
                                && !list_content(line).starts_with(pattern)
                            {
                                return None;
                            }
                            row(line)?.1
                        };
                        Some(fields)
                    })
                    .filter_map(|mut row| {
                        if fields.is_empty() {
                            return Some(EvalValue::Record(row));
                        }
                        let selected = fields
                            .iter()
                            .map(|key| Some((key.clone(), row.remove(key)?)))
                            .collect::<Option<_>>()?;
                        Some(EvalValue::Record(selected))
                    })
                    .collect();
                (output_var.clone(), EvalValue::List(rows))
            }
            ExtractionRule::TableRows {
                columns,
                output_var,
            } => (
                output_var.clone(),
                EvalValue::List(table(markdown, columns)),
            ),
            // No I/O: a compiled alias contains the stable note ID; NoteText/NoteVar resolve it via EvalContext.
            ExtractionRule::NoteReference { note_id, alias } => {
                (alias.clone(), EvalValue::Text(note_id.0.to_string()))
            }
        })
        .collect()
}

fn scalar(text: &str) -> EvalValue {
    match text.trim() {
        "true" => EvalValue::Bool(true),
        "false" => EvalValue::Bool(false),
        text => number(text).map_or_else(|| EvalValue::Text(text.to_owned()), EvalValue::Number),
    }
}

/// Extracts numeric variables from both inline assignments and key-value lines
/// so expressions and cross-note `NoteVar` lookups share one canonical view of the note.
pub fn extract_note_key_values(markdown: &str) -> BTreeMap<String, EvalValue> {
    let mut out = BTreeMap::new();
    for (name, value) in crate::inline::scan(markdown, None) {
        out.insert(name, EvalValue::Number(value));
    }
    let model = parse_document(markdown);
    for input in &model.inputs {
        out.entry(input.label.clone())
            .or_insert(EvalValue::Number(input.value));
        out.entry(input.key.clone())
            .or_insert(EvalValue::Number(input.value));
        if !model.blocked_keys.contains(&input.base_key) {
            out.entry(input.base_key.clone())
                .or_insert(EvalValue::Number(input.value));
        }
    }
    out
}

fn number(text: &str) -> Option<f64> {
    parse_number(text).map(|parsed| parsed.value)
}

fn capture(mut pattern: &str, mut line: &str) -> Option<Fields> {
    let mut out = BTreeMap::new();
    while let Some((prefix, remainder)) = pattern.split_once('{') {
        line = line.strip_prefix(prefix)?;
        let (field, remainder) = remainder.split_once('}')?;
        let separator = remainder.split('{').next()?;
        let (value, rest) = if separator.is_empty() {
            if !remainder.is_empty() {
                return None;
            }
            (line, "")
        } else {
            let index = line.find(separator)?;
            line.split_at(index)
        };
        if field.is_empty() || value.trim().is_empty() {
            return None;
        }
        let value = if field == "key" {
            EvalValue::Text(value.trim().to_owned())
        } else {
            scalar(value)
        };
        out.insert(field.to_owned(), value);
        line = rest;
        pattern = remainder;
    }
    (line == pattern).then_some(out)
}

pub(crate) fn key_value(line: &str) -> Option<(&str, f64)> {
    let (key, value) = line.split_once([':', '='])?;
    let key = key.trim();
    if !valid_label(key) {
        return None;
    }
    Some((key, number(value)?))
}

pub(crate) fn row(line: &str) -> Option<(&'static str, Fields)> {
    let item = list_content(line);
    let body = item
        .strip_prefix("[ ] ")
        .map(|text| (text, false))
        .or_else(|| {
            item.strip_prefix("[x] ")
                .or_else(|| item.strip_prefix("[X] "))
                .map(|text| (text, true))
        });
    let mut fields = BTreeMap::new();
    let kind = if let Some((text, checked)) = body.filter(|(text, _)| !text.is_empty()) {
        fields.insert("text".into(), EvalValue::Text(text.to_owned()));
        fields.insert("checked".into(), EvalValue::Bool(checked));
        "checklist"
    } else if let Some(id) = pr_number(item) {
        fields.insert("pr".into(), EvalValue::Number(id));
        "pull-request"
    } else if let Some((key, value)) = key_value(item).or_else(|| {
        let (key, tail) = item.rsplit_once(char::is_whitespace)?;
        let key = key.trim_end();
        (!key.is_empty()
            && key
                .chars()
                .all(|c| c.is_alphabetic() || matches!(c, ' ' | '_' | '-')))
        .then(|| Some((key, number(tail)?)))
        .flatten()
    }) {
        fields.insert("key".into(), EvalValue::Text(key.to_owned()));
        fields.insert("value".into(), EvalValue::Number(value));
        "number"
    } else if item.len() < line.len() && !item.is_empty() {
        "list"
    } else {
        return None;
    };
    fields
        .entry("text".into())
        .or_insert_with(|| EvalValue::Text(item.to_owned()));
    Some((kind, fields))
}

fn pr_number(item: &str) -> Option<f64> {
    let token = item
        .strip_prefix("PR #")
        .or_else(|| item.strip_prefix("PR "))
        .or_else(|| item.strip_prefix('#'))
        .or_else(|| {
            let (_, link) = item.split_once("https://")?;
            let (_, id) = link.split_once("/pull/")?;
            Some(id)
        })?;
    let i = token.bytes().take_while(u8::is_ascii_digit).count();
    if token[i..].starts_with(char::is_alphanumeric) {
        return None;
    }
    number(&token[..i])
}

fn cells(line: &str) -> Vec<&str> {
    line.trim_matches('|').split('|').map(str::trim).collect()
}

fn table(markdown: &str, columns: &[String]) -> Vec<EvalValue> {
    let mut lines = prose_lines(markdown).peekable();
    let mut rows = Vec::new();
    while let Some((line, _, text)) = lines.next() {
        if !text.contains('|') {
            continue;
        }
        let header = cells(text);
        let Some(&(separator_line, _, separator)) = lines.peek() else {
            break;
        };
        let parts = cells(separator);
        if separator_line != line + 1
            || parts.len() != header.len()
            || !parts.iter().all(|p| {
                let p = p.trim_matches(':');
                !p.is_empty() && p.bytes().all(|b| b == b'-')
            })
        {
            continue;
        }
        let selected: Vec<_> = header
            .iter()
            .enumerate()
            .filter(|(_, name)| columns.is_empty() || columns.iter().any(|column| column == **name))
            .collect();
        let mut expected = separator_line + 1;
        lines.next();
        while let Some(&(line, _, text)) = lines.peek() {
            if line != expected || !text.contains('|') {
                break;
            }
            lines.next();
            expected += 1;
            let cells = cells(text);
            if cells.len() == header.len()
                && (columns.is_empty() || selected.len() == columns.len())
            {
                rows.push(EvalValue::Record(
                    selected
                        .iter()
                        .map(|&(index, name)| ((*name).to_owned(), scalar(cells[index])))
                        .collect(),
                ));
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::number;

    #[test]
    fn parses_thousands_separators_and_decimals_without_ambiguity() {
        assert_eq!(number("$820.000"), Some(820_000.0));
        assert_eq!(number("$500.000"), Some(500_000.0));
        assert_eq!(number("$250.000"), Some(250_000.0));
        assert_eq!(number("$200000"), Some(200_000.0));
        assert_eq!(number("$1.250"), Some(1_250.0));
        assert_eq!(number("$12.50"), Some(12.5));
        assert_eq!(number("820.000"), Some(820_000.0));
        assert_eq!(number("1.200.000"), Some(1_200_000.0));
        assert_eq!(number("1,200,000"), Some(1_200_000.0));
        assert_eq!(number("1.234,56"), Some(1_234.56));
        assert_eq!(number("1,234.56"), Some(1_234.56));
        assert_eq!(number("1.125"), Some(1.125));
        assert_eq!(number("0.005"), Some(0.005));
    }
}
