use std::collections::BTreeMap;

use notes_domain::ExtractionRule;

use crate::{
    EvalValue,
    inline::{list_content, prose_lines},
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
                        let line = list_content(line);
                        if pattern.contains('{') {
                            let mut captures = capture(pattern, line)?;
                            let EvalValue::Text(key) = captures.remove("key")? else {
                                return None;
                            };
                            Some((
                                key,
                                EvalValue::Number(captures.remove("value")?.as_number().ok()?),
                            ))
                        } else {
                            if !line.starts_with(pattern) {
                                return None;
                            }
                            let (key, value) = key_value(line)?;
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

fn is_grouped_thousands(text: &str, sep: char) -> bool {
    let mut parts = text.split(sep);
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || first.len() > 3 || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut count = 0usize;
    for part in parts {
        if part.len() != 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    count > 0
}

fn number(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    let without_currency = trimmed.trim_start_matches(['$', '€', '£']);
    let has_currency = without_currency.len() != trimmed.len();
    let (sign, body) = if let Some(rest) = without_currency.strip_prefix('-') {
        ("-", rest)
    } else if let Some(rest) = without_currency.strip_prefix('+') {
        ("+", rest)
    } else {
        ("", without_currency)
    };
    if body.is_empty() {
        return None;
    }
    let has_dot = body.contains('.');
    let has_comma = body.contains(',');
    let normalized = match (has_dot, has_comma) {
        (true, true) => {
            let last_dot = body.rfind('.').unwrap();
            let last_comma = body.rfind(',').unwrap();
            let (thousands, decimal) = if last_comma > last_dot {
                ('.', ',')
            } else {
                (',', '.')
            };
            let (int_part, frac_part) = body.rsplit_once(decimal)?;
            if !is_grouped_thousands(int_part, thousands)
                || frac_part.is_empty()
                || !frac_part.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            format!("{sign}{}.{frac_part}", int_part.replace(thousands, ""))
        }
        (false, true) => {
            if is_grouped_thousands(body, ',') {
                format!("{sign}{}", body.replace(',', ""))
            } else if body.matches(',').count() == 1 {
                format!("{sign}{}", body.replace(',', "."))
            } else {
                return None;
            }
        }
        (true, false) => {
            let dots = body.matches('.').count();
            if dots > 1 && is_grouped_thousands(body, '.') {
                format!("{sign}{}", body.replace('.', ""))
            } else if dots == 1
                && is_grouped_thousands(body, '.')
                && let Some((int_part, frac_part)) = body.split_once('.')
                && !int_part.starts_with('0')
                && (has_currency || frac_part == "000")
            {
                format!("{sign}{int_part}{frac_part}")
            } else {
                format!("{sign}{body}")
            }
        }
        (false, false) => format!("{sign}{body}"),
    };
    normalized
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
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
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
    {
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
