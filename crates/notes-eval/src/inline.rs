use std::collections::BTreeMap;

use notes_domain::InlineAnnotation;

use crate::{
    EvalError,
    runtime::{divide, finite},
};

type Calculation = Result<f64, EvalError>;

/// Extract clear calculations without rewriting the note.
pub fn annotate(source: &str) -> Vec<InlineAnnotation> {
    let mut annotations = Vec::new();
    scan(source, Some(&mut annotations));
    annotations
}

pub(crate) fn scan(
    source: &str,
    mut annotations: Option<&mut Vec<InlineAnnotation>>,
) -> BTreeMap<String, f64> {
    let mut vars = BTreeMap::new();
    for (line, offset, text) in prose_lines(source) {
        let explicit = text.ends_with('=');
        let text = text.strip_suffix('=').unwrap_or(text).trim_end();
        let assignment = text
            .split_once('=')
            .filter(|(name, _)| identifier(name.trim()));
        let (name, formula) = match assignment {
            Some((name, formula)) => (Some(name.trim()), formula.trim()),
            None => {
                let formula = list_content(text);
                let word = formula
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                (
                    None,
                    if vars.contains_key(word) {
                        formula
                    } else {
                        strip_label(formula)
                    },
                )
            }
        };
        // shortcut: bound formula recursion to 256 bytes until larger editor formulas are needed.
        if formula.len() > 256 {
            continue;
        }
        let mut parser = Parser {
            rest: formula,
            vars: &vars,
            operations: 0,
            labels: name.is_none(),
        };
        let Some(result) = parser.expression(0) else {
            continue;
        };
        if !parser.rest.trim().is_empty()
            || (name.is_none()
                && parser.operations == 0
                && !(explicit && formula == list_content(text)))
        {
            continue;
        }

        if let Some(name) = name {
            if let Ok(value) = result {
                vars.insert(name.to_owned(), value);
            } else {
                vars.remove(name);
            }
        }
        if let Some(annotations) = annotations.as_mut() {
            let start = offset + (formula.as_ptr() as usize - text.as_ptr() as usize);
            let (display, value, error) = match result {
                Ok(value) => (value.to_string(), Some(value), None),
                Err(error) => {
                    let error = error.to_string();
                    (error.clone(), None, Some(error))
                }
            };
            annotations.push(InlineAnnotation {
                source_bytes: start..start + formula.len(),
                line,
                expression: formula.to_owned(),
                display,
                value,
                error,
            });
        }
    }
    vars
}

pub(crate) fn prose_lines(source: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut offset = 0;
    let mut fence = None;
    source
        .split_inclusive('\n')
        .enumerate()
        .filter_map(move |(line, raw)| {
            let text = raw.trim();
            let start = offset + raw.len() - raw.trim_start().len();
            offset += raw.len();
            if let Some(marker) = text
                .as_bytes()
                .first()
                .copied()
                .filter(|b| matches!(b, b'\x60' | b'~'))
            {
                let width = text.bytes().take_while(|b| *b == marker).count();
                if width >= 3 {
                    match fence {
                        None => fence = Some((marker, width)),
                        Some((open, count))
                            if open == marker
                                && width >= count
                                && text[width..].trim().is_empty() =>
                        {
                            fence = None
                        }
                        _ => {}
                    }
                    return None;
                }
            }
            (fence.is_none()
                && !text.is_empty()
                && !raw.starts_with("    ")
                && !raw.starts_with('\t'))
            .then_some((line, start, text))
        })
}

pub(crate) fn list_content(text: &str) -> &str {
    ["- ", "* ", "+ "]
        .into_iter()
        .find_map(|marker| text.strip_prefix(marker))
        .unwrap_or(text)
        .trim_start()
}

fn identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

fn strip_label(s: &str) -> &str {
    let Some(i) = s.find(|c: char| c.is_ascii_digit() || matches!(c, '(' | '-' | '.')) else {
        return s;
    };
    let prefix = &s[..i];
    if (s[i..].starts_with('-') && s[i + 1..].starts_with(char::is_whitespace))
        || !prefix.ends_with(char::is_whitespace)
        || !prefix
            .trim_end()
            .trim_end_matches(':')
            .split_whitespace()
            .all(identifier)
    {
        return s;
    }
    &s[i..]
}

fn date_like(s: &str) -> bool {
    let end = s
        .bytes()
        .take_while(|b| b.is_ascii_digit() || matches!(b, b'-' | b'/'))
        .count();
    let date = &s[..end];
    ['-', '/'].into_iter().any(|separator| {
        let Some((a, rest)) = date.split_once(separator) else {
            return false;
        };
        let Some((b, c)) = rest.split_once(separator) else {
            return false;
        };
        let (Ok(a_num), Ok(b_num), Ok(c_num)) =
            (a.parse::<u16>(), b.parse::<u16>(), c.parse::<u16>())
        else {
            return false;
        };
        (a.len() == 4 && (1..=12).contains(&b_num) && (1..=31).contains(&c_num))
            || (separator == '/'
                && a.len() <= 2
                && b.len() <= 2
                && c.len() >= 2
                && c.len() <= 4
                && (1..=31).contains(&a_num)
                && (1..=31).contains(&b_num)
                && (a_num <= 12 || b_num <= 12))
    })
}

struct Parser<'a> {
    rest: &'a str,
    vars: &'a BTreeMap<String, f64>,
    operations: usize,
    labels: bool,
}

impl Parser<'_> {
    fn expression(&mut self, minimum: u8) -> Option<Calculation> {
        let value = self.atom(false)?;
        self.tail(value, minimum)
    }

    fn tail(&mut self, mut value: Calculation, minimum: u8) -> Option<Calculation> {
        loop {
            self.rest = self.rest.trim_start();
            let Some(&first) = self.rest.as_bytes().first() else {
                break;
            };
            let (op, precedence, rest) = match first {
                b'+' | b'-' => (first, 1, &self.rest[1..]),
                b'*' | b'/' => (first, 2, &self.rest[1..]),
                b'%' => {
                    let Some(rest) = self.rest[1..]
                        .trim_start()
                        .strip_prefix("of")
                        .filter(|r| r.starts_with(char::is_whitespace))
                    else {
                        break;
                    };
                    (b'%', 2, rest)
                }
                _ => break,
            };
            if precedence < minimum {
                break;
            }
            let allow_label = matches!(op, b'+' | b'-') && rest.starts_with(char::is_whitespace);
            self.rest = rest;
            let rhs = self.atom(allow_label)?;
            let rhs = self.tail(rhs, precedence + 1)?;
            self.operations += 1;
            value = value.and_then(|left| {
                let right = rhs?;
                match op {
                    b'+' => finite(left + right),
                    b'-' => finite(left - right),
                    b'*' => finite(left * right),
                    b'/' => divide(left, right),
                    _ => finite((left / 100.0) * right),
                }
            });
        }
        Some(value)
    }

    fn atom(&mut self, allow_label: bool) -> Option<Calculation> {
        self.rest = self.rest.trim_start();
        if date_like(self.rest) {
            return None;
        }
        if let Some(rest) = self.rest.strip_prefix('-') {
            self.rest = rest;
            return Some(self.atom(false)?.map(|value| -value));
        }
        if let Some(rest) = self.rest.strip_prefix('(') {
            self.rest = rest;
            let result = self.expression(0)?;
            self.rest = self.rest.strip_prefix(')')?;
            return Some(result);
        }
        let end = self
            .rest
            .find(|c: char| c != '_' && !c.is_alphanumeric())
            .unwrap_or(self.rest.len());
        let word = &self.rest[..end];
        if identifier(word) {
            let rest = &self.rest[end..];
            if let Some(&value) = self.vars.get(word) {
                self.rest = rest;
                return Some(Ok(value));
            }
            if self.labels && allow_label && rest.starts_with(char::is_whitespace) {
                let formula = strip_label(self.rest);
                if formula.len() < self.rest.len() {
                    self.rest = formula;
                    return self.atom(false);
                }
            }
            return None;
        }
        let end = self
            .rest
            .bytes()
            .take_while(|c| c.is_ascii_digit() || *c == b'.')
            .count();
        let (number, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(finite(number.parse().ok()?))
    }
}
