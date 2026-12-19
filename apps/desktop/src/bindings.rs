use std::{collections::HashMap, ops::Range};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NumericBinding {
    pub key: String,
    pub label: String,
    pub range: Range<usize>,
    pub value: f64,
    row: String,
}

fn key(label: &str) -> String {
    label
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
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

fn literal(text: &str) -> Option<f64> {
    // shortcut: use plain signed decimals; extend only when localized notation round-trips.
    if !text
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

pub(crate) struct Inputs {
    writable: Vec<NumericBinding>,
    blocked: std::collections::HashSet<String>,
}

impl std::ops::Deref for Inputs {
    type Target = [NumericBinding];

    fn deref(&self) -> &Self::Target {
        &self.writable
    }
}

pub(crate) fn discover(source: &str) -> Inputs {
    let mut inputs = Vec::new();
    let mut counts = HashMap::new();
    let mut offset = 0;
    let mut fence = None;
    let mut html_code = None;
    let mut assignments = None;
    for raw in source.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let indent = &raw[..raw.len() - raw.trim_start_matches([' ', '\t']).len()];
        let trimmed = raw.trim();
        let text = list_content(trimmed);
        if html_code.is_some() || fence.is_none() && text.starts_with('<') {
            let lower = text.to_ascii_lowercase();
            if let Some(end) = html_code {
                if lower.contains(end) {
                    html_code = None;
                }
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
                continue;
            }
        }
        if fence.is_some() || indent.len() >= 4 || indent.contains('\t') {
            continue;
        }
        let Some(separator) = text.find([':', '=']) else {
            continue;
        };
        let label = text[..separator].trim_end();
        let normalized = key(label);
        if normalized.is_empty()
            || !label.chars().any(char::is_alphabetic)
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        {
            continue;
        }
        *counts.entry(normalized.clone()).or_insert(0) += 1;
        let rhs = text[separator + 1..].trim();
        let token = rhs.strip_prefix(['$', '€', '£']).unwrap_or(rhs);
        let Some(value) = literal(token) else {
            continue;
        };
        let begin = start + (token.as_ptr() as usize - raw.as_ptr() as usize);
        let range = begin..begin + token.len();
        if text.as_bytes()[separator] == b'='
            && !assignments
                .get_or_insert_with(|| {
                    notes_eval::annotate(source)
                        .into_iter()
                        .map(|annotation| (annotation.source_bytes, annotation.value))
                        .collect::<HashMap<_, _>>()
                })
                .get(&(begin - (rhs.len() - token.len())..range.end))
                .is_some_and(|result| *result == Some(value))
        {
            continue;
        }
        inputs.push(NumericBinding {
            key: normalized,
            label: label.to_owned(),
            range,
            value,
            row: raw.to_owned(),
        });
    }
    inputs.retain(|input| counts[&input.key] == 1);
    for input in &inputs {
        counts.remove(&input.key);
    }
    Inputs {
        writable: inputs,
        blocked: counts.into_keys().collect(),
    }
}

pub(crate) fn match_slider<'a>(
    bindings: &'a Inputs,
    id: &str,
    label: &str,
) -> Option<&'a NumericBinding> {
    let (id, label) = (key(id), key(label));
    if bindings.blocked.contains(&id) || bindings.blocked.contains(&label) {
        return None;
    }
    let mut candidates = bindings
        .iter()
        .filter(|input| input.key == id || input.key == label);
    let input = candidates.next()?;
    candidates.next().is_none().then_some(input)
}

fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

fn format_like(token: &str, value: f64) -> String {
    let value = normalize_zero(value);
    let negative = value.is_sign_negative();
    let sign = if negative {
        "-"
    } else if token.starts_with('+') {
        "+"
    } else {
        ""
    };
    let unsigned = token.trim_start_matches(['+', '-']);
    let rendered = value.abs().to_string();
    let (whole, fraction) = rendered.split_once('.').unwrap_or((&rendered, ""));
    let (old_whole, old_fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let whole = if old_whole.is_empty() && whole == "0" {
        String::new()
    } else if old_whole.starts_with('0') && old_whole.len() > 1 {
        format!("{whole:0>width$}", width = old_whole.len())
    } else {
        whole.to_owned()
    };
    if unsigned.contains('.') || !fraction.is_empty() {
        let width = old_fraction.len();
        format!("{sign}{whole}.{fraction:0<width$}")
    } else {
        format!("{sign}{whole}")
    }
}

pub(crate) fn apply(source: &str, edits: &[(&NumericBinding, f64)]) -> Option<String> {
    if edits.is_empty() {
        return Some(source.to_owned());
    }
    let current = discover(source);
    let by_key: HashMap<_, _> = current
        .iter()
        .map(|input| (input.key.as_str(), input))
        .collect();
    let mut ordered = edits.to_vec();
    ordered.sort_unstable_by_key(|(input, _)| input.range.start);
    let mut end = 0;
    let mut updated = String::with_capacity(source.len());
    for &(input, raw_value) in &ordered {
        let value = normalize_zero(raw_value);
        if !value.is_finite()
            || input.range.start < end
            || by_key.get(input.key.as_str()) != Some(&input)
        {
            return None;
        }
        updated.push_str(&source[end..input.range.start]);
        let token = &source[input.range.clone()];
        if value.to_bits() == normalize_zero(input.value).to_bits() {
            updated.push_str(token);
        } else {
            updated.push_str(&format_like(token, value));
        }
        end = input.range.end;
    }
    updated.push_str(&source[end..]);

    let discovered = discover(&updated);
    let by_key: HashMap<_, _> = discovered
        .iter()
        .map(|input| (input.key.as_str(), input.value))
        .collect();
    ordered
        .iter()
        .all(|(input, value)| {
            by_key
                .get(input.key.as_str())
                .is_some_and(|result| {
                    normalize_zero(*result).to_bits() == normalize_zero(*value).to_bits()
                })
        })
        .then_some(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_update_only_unique_numeric_literals_and_preserve_surroundings() {
        let source = "# Plan\r\n\r\n- Autobús: €07.50  \r\nunits = 3\r\nTotal = units * 2\r\n";
        let inputs = discover(source);
        assert_eq!(
            inputs
                .iter()
                .map(|input| (
                    input.key.as_str(),
                    &source[input.range.clone()],
                    input.value
                ))
                .collect::<Vec<_>>(),
            [("autobús", "07.50", 7.5), ("units", "3", 3.0)]
        );
        assert_eq!(
            apply(source, &[(&inputs[1], 40.0), (&inputs[0], 8.25)]).as_deref(),
            Some("# Plan\r\n\r\n- Autobús: €08.25  \r\nunits = 40\r\nTotal = units * 2\r\n")
        );
    }

    #[test]
    fn bindings_ignore_code_and_refuse_duplicate_or_computed_labels() {
        let source = "\x60\x60\x60js\nIgnore: 6\n\x60\x60\x60\n    Ignore: 5\n \tIgnore: 4\n- \x60\x60\x60\n  Ignore: 3\n  \x60\x60\x60\n1. ~~~\n   Ignore: 2\n   ~~~\n<PRE>\nIgnore: 1\n</PRE>\n    ~~~\nUnit cost: 10\nunit_cost = 12 * 2\nPrice: 6\nQuantity: 2";
        let inputs = discover(source);
        assert_eq!(
            inputs
                .iter()
                .map(|input| input.label.as_str())
                .collect::<Vec<_>>(),
            ["Price", "Quantity"]
        );
        assert_eq!(match_slider(&inputs, "price", "Price").unwrap().value, 6.0);
        assert!(match_slider(&inputs, "quantity", "Price").is_none());
        assert!(match_slider(&inputs, "unit-cost", "Unit cost").is_none());
        assert!(match_slider(&inputs, "unit-cost", "Price").is_none());
        assert!(match_slider(&inputs, "quantity", "Unit cost").is_none());
        assert!(match_slider(&inputs, "slider-1", "Price").is_some());
    }

    #[test]
    fn bindings_refuse_any_invalid_edit_without_applying_other_changes() {
        let source = "a = 1.25\nB: 15\n";
        let inputs = discover(source);
        let first = &inputs[0];
        let second = &inputs[1];
        assert!(apply(source, &[(first, 1.125), (second, 20.0)]).is_none());
        assert!(apply(source, &[(first, 1.5), (second, f64::INFINITY)]).is_none());
        assert!(apply(source, &[(second, 11.0), (second, 20.0)]).is_none());
        assert!(apply("a = 1.25\nB= 15\n", &[(second, 20.0)]).is_none());
        assert!(apply("a = 1.25\nB: 15\nB: 14\n", &[(second, 20.0)]).is_none());
        assert_eq!(apply(source, &[(first, 1.25)]).as_deref(), Some(source));
        assert_eq!(
            apply(source, &[(second, -0.0)]).as_deref(),
            Some("a = 1.25\nB: 0\n")
        );
    }
}
