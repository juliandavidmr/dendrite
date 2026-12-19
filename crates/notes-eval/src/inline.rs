use std::collections::BTreeMap;

use notes_domain::InlineAnnotation;

use crate::{
    EvalError,
    runtime::{divide, finite},
};

type Calculation = Result<f64, EvalError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct NumberStyle {
    currency: Option<char>,
    thousands_sep: Option<char>,
    suffix: Option<&'static str>,
}

impl NumberStyle {
    fn is_styled(self) -> bool {
        self.currency.is_some() || self.thousands_sep.is_some() || self.suffix.is_some()
    }

    fn has_currency(self) -> bool {
        self.currency.is_some() || self.suffix.is_some()
    }

    fn merge(&mut self, other: Self) {
        if self.currency.is_none() {
            self.currency = other.currency;
        }
        if self.thousands_sep.is_none() {
            self.thousands_sep = other.thousands_sep;
        }
        if self.suffix.is_none() {
            self.suffix = other.suffix;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct StyledNumber {
    value: f64,
    style: NumberStyle,
}

struct PendingProse {
    line: usize,
    offset: usize,
    len: usize,
    calc: ProseCalc,
}

struct ProseCalc {
    value: f64,
    expression: String,
    display: String,
}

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
    let mut pending_prose: Option<PendingProse> = None;
    let mut section_values: Vec<(f64, String, NumberStyle)> = Vec::new();

    for (line, offset, text) in prose_lines(source) {
        if text.starts_with('#') {
            flush_pending_prose(&mut pending_prose, annotations.as_deref_mut());
            section_values.clear();
            continue;
        }

        if is_target_line(text) {
            if let Some(pending) = pending_prose.take() {
                if let Some(annotations) = annotations.as_mut() {
                    annotations.push(InlineAnnotation {
                        source_bytes: offset..offset + text.len(),
                        line,
                        expression: pending.calc.expression,
                        display: pending.calc.display,
                        value: Some(pending.calc.value),
                        error: None,
                    });
                }
                section_values.clear();
                continue;
            }
            if !section_values.is_empty() {
                let mut total = 0.0;
                let mut style = NumberStyle::default();
                let mut parts = Vec::with_capacity(section_values.len());
                for (val, label, item_style) in section_values.drain(..) {
                    total += val;
                    style.merge(item_style);
                    parts.push(label);
                }
                if let Ok(total) = finite(total)
                    && let Some(annotations) = annotations.as_mut()
                {
                    let display = format_styled_number(total, style);
                    annotations.push(InlineAnnotation {
                        source_bytes: offset..offset + text.len(),
                        line,
                        expression: parts.join(" + "),
                        display,
                        value: Some(total),
                        error: None,
                    });
                }
                continue;
            }
        }

        let explicit = text.ends_with('=');
        let stripped = text.strip_suffix('=').unwrap_or(text).trim_end();
        let assignment = stripped
            .split_once('=')
            .filter(|(name, _)| assignment_label(name.trim()));
        let (name, formula) = match assignment {
            Some((name, formula)) => (Some(name.trim()), formula.trim()),
            None => {
                let formula = list_content(stripped);
                let starts_with_var = |s: &str| {
                    let word = s
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or("");
                    lookup_var(&vars, word).is_some()
                };
                let formula = if starts_with_var(formula) {
                    formula
                } else if let Some((label, rest)) = formula.rsplit_once(": ")
                    && !label.trim().is_empty()
                    && starts_with_var(rest.trim_start())
                {
                    // "Per person: total / travelers =" labels a formula over note variables.
                    rest.trim_start()
                } else {
                    strip_label(formula)
                };
                (None, formula)
            }
        };

        let mut matched_standard = false;
        let mut parser = Parser {
            rest: formula,
            vars: &vars,
            operations: 0,
            depth: 0,
            labels: name.is_none(),
            style: NumberStyle::default(),
        };
        if let Some(result) = parser.expression(0)
            && parser.rest.trim().is_empty()
            && (name.is_some()
                || parser.operations > 0
                || (explicit && formula == list_content(stripped)))
        {
            matched_standard = true;
            let style = parser.style;
            flush_pending_prose(&mut pending_prose, annotations.as_deref_mut());
            if let Some(name) = name {
                if let Ok(value) = result {
                    vars.insert(name.to_owned(), value);
                } else {
                    vars.remove(name);
                }
            }
            if let Ok(value) = result {
                let display = if style.is_styled() {
                    format_styled_number(value, style)
                } else {
                    value.to_string()
                };
                section_values.push((value, display.clone(), style));
            }
            if let Some(annotations) = annotations.as_mut() {
                let start = offset + (formula.as_ptr() as usize - text.as_ptr() as usize);
                let (display, value, error) = match result {
                    Ok(value) => {
                        let display = if style.is_styled() {
                            format_styled_number(value, style)
                        } else {
                            value.to_string()
                        };
                        (display, Some(value), None)
                    }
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

        if !matched_standard {
            if let Some(calc) = parse_prose_calculation(text) {
                flush_pending_prose(&mut pending_prose, annotations.as_deref_mut());
                section_values.clear();
                pending_prose = Some(PendingProse {
                    line,
                    offset,
                    len: text.len(),
                    calc,
                });
            } else if let Some((label, value)) = crate::extract::key_value(list_content(text)) {
                vars.insert(label.to_owned(), value);
                let key = crate::document::normalize_key(label);
                vars.entry(key).or_insert(value);
                let base_key = crate::document::normalize_base_key(label);
                vars.entry(base_key).or_insert(value);
            }
        }
    }

    flush_pending_prose(&mut pending_prose, annotations);
    vars
}

fn flush_pending_prose(
    pending: &mut Option<PendingProse>,
    annotations: Option<&mut Vec<InlineAnnotation>>,
) {
    if let Some(pending) = pending.take()
        && let Some(annotations) = annotations
    {
        annotations.push(InlineAnnotation {
            source_bytes: pending.offset..pending.offset + pending.len,
            line: pending.line,
            expression: pending.calc.expression,
            display: pending.calc.display,
            value: Some(pending.calc.value),
            error: None,
        });
    }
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

fn assignment_label(s: &str) -> bool {
    !s.is_empty() && s.split_whitespace().all(identifier)
}

fn lookup_var(vars: &BTreeMap<String, f64>, word: &str) -> Option<f64> {
    if let Some(&value) = vars.get(word) {
        return Some(value);
    }
    let needle = word.to_lowercase();
    vars.iter()
        .find(|(key, _)| key.to_lowercase() == needle)
        .map(|(_, &value)| value)
}

fn strip_label(s: &str) -> &str {
    // Any sentence, commas and all, can label a calculation after its last ": ". Whether what
    // follows really is a formula is still up to the parser ("Nota: 3 manzanas" is not).
    if let Some((label, formula)) = s.rsplit_once(": ")
        && !label.trim().is_empty()
        && formula.trim_start().starts_with(|c: char| {
            c.is_ascii_digit() || matches!(c, '(' | '-' | '.' | '$' | '€' | '£')
        })
    {
        return formula.trim_start();
    }
    let Some(i) =
        s.find(|c: char| c.is_ascii_digit() || matches!(c, '(' | '-' | '.' | '$' | '€' | '£'))
    else {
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

/// Deepest run of parentheses or unary minus a formula may nest. It bounds the parser's
/// recursion (and so its stack), whatever the length of the line.
const MAX_NESTING: u16 = 64;

struct Parser<'a> {
    rest: &'a str,
    vars: &'a BTreeMap<String, f64>,
    operations: usize,
    /// Current nesting of parentheses and unary minus (see [`MAX_NESTING`]).
    depth: u16,
    labels: bool,
    style: NumberStyle,
}

impl Parser<'_> {
    /// Runs `parse` one nesting level deeper, or gives up past [`MAX_NESTING`].
    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if self.depth >= MAX_NESTING {
            return None;
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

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
            return Some(
                self.nested(|parser| parser.atom(false))?
                    .map(|value| -value),
            );
        }
        if let Some(rest) = self.rest.strip_prefix('(') {
            self.rest = rest;
            let result = self.nested(|parser| parser.expression(0))?;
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
            if let Some(value) = lookup_var(self.vars, word) {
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
        let (num, consumed) = parse_styled_number(self.rest)?;
        self.style.merge(num.style);
        self.rest = &self.rest[consumed..];
        Some(finite(num.value))
    }
}

fn parse_styled_number(s: &str) -> Option<(StyledNumber, usize)> {
    let mut chars = s.chars();
    let first = chars.next()?;
    let (currency, after_currency) = if matches!(first, '$' | '€' | '£') {
        let rest = &s[first.len_utf8()..];
        let trimmed = rest.trim_start_matches(' ');
        if trimmed
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_digit() || *b == b'.')
        {
            (Some(first), trimmed)
        } else {
            return None;
        }
    } else {
        (None, s)
    };

    let prefix_len = s.len() - after_currency.len();

    // Try dot-thousands: 1..=3 digits followed by one or more `.ddd` groups, not followed by digit or `.d`.
    if let Some((value, num_len)) =
        parse_grouped_number(after_currency, b'.', b',', currency.is_some())
    {
        return Some((
            StyledNumber {
                value,
                style: NumberStyle {
                    currency,
                    thousands_sep: Some('.'),
                    suffix: None,
                },
            },
            prefix_len + num_len,
        ));
    }

    // Try comma-thousands: 1..=3 digits followed by one or more `,ddd` groups, not followed by digit.
    if let Some((value, num_len)) =
        parse_grouped_number(after_currency, b',', b'.', currency.is_some())
    {
        return Some((
            StyledNumber {
                value,
                style: NumberStyle {
                    currency,
                    thousands_sep: Some(','),
                    suffix: None,
                },
            },
            prefix_len + num_len,
        ));
    }

    // Plain number (digits and optional single decimal `.`).
    let bytes = after_currency.as_bytes();
    let mut i = 0;
    let mut seen_digit = false;
    let mut seen_dot = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            seen_digit = true;
            i += 1;
        } else if bytes[i] == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if !seen_digit {
        return None;
    }
    let value: f64 = after_currency[..i].parse().ok()?;
    Some((
        StyledNumber {
            value,
            style: NumberStyle {
                currency,
                thousands_sep: None,
                suffix: None,
            },
        },
        prefix_len + i,
    ))
}

fn parse_grouped_number(
    s: &str,
    group_sep: u8,
    decimal_sep: u8,
    has_currency: bool,
) -> Option<(f64, usize)> {
    let bytes = s.as_bytes();
    let head = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if !(1..=3).contains(&head) {
        return None;
    }
    let mut pos = head;
    let mut groups = 0usize;
    while pos + 4 <= bytes.len()
        && bytes[pos] == group_sep
        && bytes[pos + 1].is_ascii_digit()
        && bytes[pos + 2].is_ascii_digit()
        && bytes[pos + 3].is_ascii_digit()
    {
        pos += 4;
        groups += 1;
    }
    if groups == 0 {
        return None;
    }
    // Reject if immediately followed by another digit (e.g. `1.2500`) or another group_sep + digit (e.g. `1.250.5`).
    if bytes.get(pos).is_some_and(|b| b.is_ascii_digit()) {
        return None;
    }
    if bytes.get(pos) == Some(&group_sep) && bytes.get(pos + 1).is_some_and(|b| b.is_ascii_digit())
    {
        return None;
    }
    let has_decimal = bytes.get(pos) == Some(&decimal_sep)
        && bytes.get(pos + 1).is_some_and(|b| b.is_ascii_digit());
    // Align single-dot disambiguation with `number::parse_number` so values like `1.125`
    // stay decimal unless marked with currency, `.000`, multiple groups, or a decimal comma.
    if group_sep == b'.' && groups == 1 && !has_decimal {
        let starts_with_zero = bytes[0] == b'0';
        let frac_is_triple_zero = &bytes[head + 1..pos] == b"000";
        if starts_with_zero || (!has_currency && !frac_is_triple_zero) {
            return None;
        }
    }

    let mut clean = String::with_capacity(pos + 4);
    for &b in &bytes[..pos] {
        if b != group_sep {
            clean.push(b as char);
        }
    }

    // Optional decimal fraction using `decimal_sep`.
    if has_decimal {
        pos += 1;
        clean.push('.');
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            clean.push(bytes[pos] as char);
            pos += 1;
        }
    }

    let value: f64 = clean.parse().ok()?;
    Some((value, pos))
}

fn format_qty(value: f64) -> String {
    if value.is_finite() && (value - value.round()).abs() < 1e-9 && value.abs() < 1e15 {
        format!("{}", value.round() as i64)
    } else {
        value.to_string()
    }
}

fn format_styled_number(value: f64, style: NumberStyle) -> String {
    if !style.is_styled() {
        return format_qty(value);
    }
    let negative = value < 0.0;
    let abs = value.abs();
    let (int_part, frac_part) = if abs < 1e15 && (abs - abs.round()).abs() < 1e-9 {
        (abs.round() as u64, None)
    } else if abs < 1e15 {
        let rounded = if (abs * 100.0 - (abs * 100.0).round()).abs() < 1e-6 {
            (abs * 100.0).round() / 100.0
        } else {
            (abs * 10_000.0).round() / 10_000.0
        };
        let int_p = rounded.trunc() as u64;
        let formatted = format!("{rounded:.4}");
        let frac = formatted
            .split_once('.')
            .map(|(_, f)| f.trim_end_matches('0').to_owned())
            .filter(|f| !f.is_empty());
        (int_p, frac)
    } else {
        return value.to_string();
    };

    let int_digits = int_part.to_string();
    let grouped = if let Some(sep) = style.thousands_sep {
        let len = int_digits.len();
        let mut out = String::with_capacity(len + len / 3);
        for (idx, ch) in int_digits.chars().enumerate() {
            if idx > 0 && (len - idx).is_multiple_of(3) {
                out.push(sep);
            }
            out.push(ch);
        }
        out
    } else {
        int_digits
    };

    let decimal_sep = if style.thousands_sep == Some('.') {
        ','
    } else {
        '.'
    };

    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if let Some(curr) = style.currency {
        out.push(curr);
    }
    out.push_str(&grouped);
    if let Some(frac) = frac_part {
        out.push(decimal_sep);
        out.push_str(&frac);
    }
    if let Some(suffix) = style.suffix {
        out.push(' ');
        out.push_str(suffix);
    }
    out
}

fn is_target_line(text: &str) -> bool {
    let content = list_content(text);
    let Some((raw_label, raw_rest)) = content.split_once(':') else {
        return false;
    };
    let label = raw_label
        .trim()
        .trim_matches(['*', '_', '`'])
        .trim()
        .to_lowercase();
    let is_total_label = matches!(
        label.as_str(),
        "total"
            | "total a pagar"
            | "total to pay"
            | "grand total"
            | "resultado"
            | "result"
            | "subtotal"
            | "monto total"
            | "monto a pagar"
            | "importe total"
            | "importe"
            | "a pagar"
            | "balance"
            | "saldo"
            | "neto"
            | "total neto"
            | "net total"
    );
    if !is_total_label {
        return false;
    }
    let rest = raw_rest.trim().trim_start_matches(['$', '€', '£']).trim();
    rest.is_empty()
        || matches!(rest, "[ ]" | "[]" | "?" | "??" | "???")
        || rest.chars().all(|c| c == '_')
}

#[derive(Debug, Clone)]
enum ProseToken {
    Word(String),
    Number {
        value: f64,
        style: NumberStyle,
        is_percent: bool,
    },
    At,
}

fn tokenize_prose(text: &str) -> Vec<ProseToken> {
    let mut tokens: Vec<ProseToken> = Vec::new();
    let mut pending_currency: Option<char> = None;

    for raw in text.split_whitespace() {
        let trimmed = raw
            .trim_start_matches(['(', '[', '{', '"', '\'', '¿', '¡'])
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'']);
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "@" {
            pending_currency = None;
            tokens.push(ProseToken::At);
            continue;
        }
        if matches!(trimmed, "$" | "€" | "£") {
            pending_currency = trimmed.chars().next();
            continue;
        }
        if trimmed == "%" {
            pending_currency = None;
            if let Some(ProseToken::Number { is_percent, .. }) = tokens.last_mut() {
                *is_percent = true;
            }
            continue;
        }

        let (body, is_percent) = match trimmed.strip_suffix('%') {
            Some(prefix) if !prefix.is_empty() => (prefix, true),
            _ => (trimmed, false),
        };

        if !date_like(body)
            && let Some((mut num, consumed)) = parse_styled_number(body)
            && consumed == body.len()
        {
            if let Some(curr) = pending_currency.take()
                && num.style.currency.is_none()
            {
                num.style.currency = Some(curr);
            }
            tokens.push(ProseToken::Number {
                value: num.value,
                style: num.style,
                is_percent,
            });
            continue;
        }

        pending_currency = None;
        tokens.push(ProseToken::Word(trimmed.to_lowercase()));
    }

    fold_trailing_currencies(tokens)
}

fn match_trailing_currency(word: &str, next: Option<&ProseToken>) -> Option<(NumberStyle, usize)> {
    match word {
        "peso" | "pesos" => {
            if let Some(ProseToken::Word(nat)) = next {
                let nat_style = match nat.as_str() {
                    "colombiano" | "colombianos" => Some(NumberStyle {
                        currency: Some('$'),
                        thousands_sep: Some('.'),
                        suffix: Some("COP"),
                    }),
                    "mexicano" | "mexicanos" => Some(NumberStyle {
                        currency: Some('$'),
                        thousands_sep: Some(','),
                        suffix: Some("MXN"),
                    }),
                    "argentino" | "argentinos" => Some(NumberStyle {
                        currency: Some('$'),
                        thousands_sep: Some('.'),
                        suffix: Some("ARS"),
                    }),
                    "chileno" | "chilenos" => Some(NumberStyle {
                        currency: Some('$'),
                        thousands_sep: Some('.'),
                        suffix: Some("CLP"),
                    }),
                    "uruguayo" | "uruguayos" => Some(NumberStyle {
                        currency: Some('$'),
                        thousands_sep: Some('.'),
                        suffix: Some("UYU"),
                    }),
                    _ => None,
                };
                if let Some(style) = nat_style {
                    return Some((style, 2));
                }
            }
            Some((
                NumberStyle {
                    currency: Some('$'),
                    thousands_sep: Some('.'),
                    suffix: None,
                },
                1,
            ))
        }
        "cop" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some('.'),
                suffix: Some("COP"),
            },
            1,
        )),
        "ars" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some('.'),
                suffix: Some("ARS"),
            },
            1,
        )),
        "clp" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some('.'),
                suffix: Some("CLP"),
            },
            1,
        )),
        "uyu" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some('.'),
                suffix: Some("UYU"),
            },
            1,
        )),
        "mxn" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some(','),
                suffix: Some("MXN"),
            },
            1,
        )),
        "usd" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some(','),
                suffix: Some("USD"),
            },
            1,
        )),
        "eur" => Some((
            NumberStyle {
                currency: Some('€'),
                thousands_sep: Some('.'),
                suffix: Some("EUR"),
            },
            1,
        )),
        "gbp" => Some((
            NumberStyle {
                currency: Some('£'),
                thousands_sep: Some(','),
                suffix: Some("GBP"),
            },
            1,
        )),
        "pen" | "sol" | "soles" => Some((
            NumberStyle {
                currency: None,
                thousands_sep: Some(','),
                suffix: Some("PEN"),
            },
            1,
        )),
        "brl" | "real" | "reales" => Some((
            NumberStyle {
                currency: None,
                thousands_sep: Some('.'),
                suffix: Some("BRL"),
            },
            1,
        )),
        "dolar" | "dólar" | "dolares" | "dólares" | "dollar" | "dollars" => Some((
            NumberStyle {
                currency: Some('$'),
                thousands_sep: Some(','),
                suffix: None,
            },
            1,
        )),
        "euro" | "euros" => Some((
            NumberStyle {
                currency: Some('€'),
                thousands_sep: Some('.'),
                suffix: None,
            },
            1,
        )),
        "libra" | "libras" | "pound" | "pounds" => Some((
            NumberStyle {
                currency: Some('£'),
                thousands_sep: Some(','),
                suffix: None,
            },
            1,
        )),
        _ => None,
    }
}

fn fold_trailing_currencies(tokens: Vec<ProseToken>) -> Vec<ProseToken> {
    let mut folded = Vec::with_capacity(tokens.len());
    let mut idx = 0usize;
    while idx < tokens.len() {
        if let ProseToken::Number {
            value,
            mut style,
            is_percent: false,
        } = tokens[idx]
            && let Some(ProseToken::Word(word)) = tokens.get(idx + 1)
            && let Some((trailing_style, consumed)) =
                match_trailing_currency(word, tokens.get(idx + 2))
        {
            style.merge(trailing_style);
            folded.push(ProseToken::Number {
                value,
                style,
                is_percent: false,
            });
            idx += 1 + consumed;
            continue;
        }
        folded.push(tokens[idx].clone());
        idx += 1;
    }
    folded
}

fn is_price_preposition(token: &ProseToken) -> bool {
    matches!(token, ProseToken::At)
        || matches!(
            token,
            ProseToken::Word(w) if matches!(w.as_str(), "de" | "a" | "por" | "at" | "of")
        )
}

fn is_connector(token: &ProseToken) -> bool {
    matches!(
        token,
        ProseToken::Word(w)
            if matches!(
                w.as_str(),
                "de" | "del" | "of" | "en" | "un" | "una" | "a" | "an" | "por" | "for" | "in" | "es" | "is"
            )
    )
}

fn is_base_keyword(word: &str) -> bool {
    matches!(
        word,
        "subtotal"
            | "precio"
            | "price"
            | "costo"
            | "cost"
            | "valor"
            | "value"
            | "monto"
            | "amount"
            | "cuenta"
            | "bill"
            | "cena"
            | "compra"
            | "pedido"
            | "order"
    )
}

fn is_discount_keyword(word: &str) -> bool {
    matches!(
        word,
        "descuento" | "dto" | "off" | "discount" | "rebaja" | "menos"
    )
}

fn is_surcharge_keyword(word: &str) -> bool {
    matches!(
        word,
        "iva"
            | "impuesto"
            | "tax"
            | "propina"
            | "tip"
            | "recargo"
            | "comisión"
            | "comision"
            | "fee"
    )
}

fn is_additive_keyword(word: &str) -> bool {
    matches!(
        word,
        "envío"
            | "envio"
            | "flete"
            | "despacho"
            | "shipping"
            | "delivery"
            | "domicilio"
            | "extra"
            | "servicio"
            | "más"
            | "mas"
            | "plus"
    )
}

fn is_subtractive_keyword(word: &str) -> bool {
    matches!(
        word,
        "cupón"
            | "cupon"
            | "coupon"
            | "anticipo"
            | "abono"
            | "crédito"
            | "credito"
            | "credit"
            | "menos"
            | "descuento"
            | "discount"
            | "rebaja"
            | "off"
    )
}

fn per_unit_marker_len(tokens: &[ProseToken], idx: usize) -> usize {
    match (tokens.get(idx), tokens.get(idx + 1)) {
        (Some(ProseToken::Word(a)), Some(ProseToken::Word(b)))
            if a == "cada" && matches!(b.as_str(), "uno" | "una") =>
        {
            2
        }
        (Some(ProseToken::Word(a)), _) if matches!(a.as_str(), "c/u" | "each" | "per") => 1,
        _ => 0,
    }
}

fn find_percent_ahead(tokens: &[ProseToken], start: usize) -> Option<(f64, usize)> {
    let mut j = start;
    while j < tokens.len() && j - start <= 2 {
        match &tokens[j] {
            ProseToken::Number {
                value,
                is_percent: true,
                ..
            } => return Some((*value, j + 1)),
            t if is_connector(t) => j += 1,
            _ => break,
        }
    }
    None
}

fn find_amount_ahead(tokens: &[ProseToken], start: usize) -> Option<(f64, NumberStyle, usize)> {
    let mut j = start;
    while j < tokens.len() && j - start <= 2 {
        match &tokens[j] {
            ProseToken::Number {
                value,
                style,
                is_percent: false,
            } => return Some((*value, *style, j + 1)),
            t if is_connector(t) => j += 1,
            _ => break,
        }
    }
    None
}

fn find_keyword_ahead<F>(tokens: &[ProseToken], start: usize, pred: F) -> Option<usize>
where
    F: Fn(&str) -> bool,
{
    let mut j = start;
    while j < tokens.len() && j - start <= 2 {
        match &tokens[j] {
            ProseToken::Word(w) if pred(w) => return Some(j + 1),
            t if is_connector(t) => j += 1,
            _ => break,
        }
    }
    None
}

fn parse_prose_calculation(text: &str) -> Option<ProseCalc> {
    let tokens = tokenize_prose(text);
    if tokens.len() < 2 {
        return None;
    }

    let mut total: Option<f64> = None;
    let mut formula = String::new();
    let mut style = NumberStyle::default();
    let mut operations = 0usize;
    let mut i = 0usize;

    while i < tokens.len() {
        if let Some(current) = total {
            // Pattern 2a: keyword BEFORE percentage
            if let ProseToken::Word(w) = &tokens[i] {
                let is_disc = is_discount_keyword(w);
                let is_surch = is_surcharge_keyword(w);
                if (is_disc || is_surch)
                    && let Some((pct, next_i)) = find_percent_ahead(&tokens, i + 1)
                {
                    let next_val = if is_disc {
                        finite(current * (1.0 - pct / 100.0)).ok()?
                    } else {
                        finite(current * (1.0 + pct / 100.0)).ok()?
                    };
                    let sign = if is_disc { '-' } else { '+' };
                    formula.push_str(&format!(" × (1 {sign} {}%)", format_qty(pct)));
                    total = Some(next_val);
                    operations += 1;
                    i = next_i;
                    continue;
                }
            }

            // Pattern 2b: percentage BEFORE keyword
            if let ProseToken::Number {
                value: pct,
                is_percent: true,
                ..
            } = &tokens[i]
            {
                if let Some(next_i) = find_keyword_ahead(&tokens, i + 1, is_discount_keyword) {
                    let next_val = finite(current * (1.0 - pct / 100.0)).ok()?;
                    formula.push_str(&format!(" × (1 - {}%)", format_qty(*pct)));
                    total = Some(next_val);
                    operations += 1;
                    i = next_i;
                    continue;
                }
                if let Some(next_i) = find_keyword_ahead(&tokens, i + 1, is_surcharge_keyword) {
                    let next_val = finite(current * (1.0 + pct / 100.0)).ok()?;
                    formula.push_str(&format!(" × (1 + {}%)", format_qty(*pct)));
                    total = Some(next_val);
                    operations += 1;
                    i = next_i;
                    continue;
                }
            }

            // Pattern 2c: keyword BEFORE fixed amount
            if let ProseToken::Word(w) = &tokens[i] {
                let is_add = is_additive_keyword(w);
                let is_sub = !is_add && is_subtractive_keyword(w);
                if (is_add || is_sub)
                    && let Some((amt, amt_style, next_i)) = find_amount_ahead(&tokens, i + 1)
                {
                    style.merge(amt_style);
                    let display_style = if amt_style.is_styled() {
                        amt_style
                    } else {
                        style
                    };
                    let amt_str = format_styled_number(amt, display_style);
                    let next_val = if is_add {
                        finite(current + amt).ok()?
                    } else {
                        finite(current - amt).ok()?
                    };
                    let sign = if is_add { '+' } else { '-' };
                    formula.push_str(&format!(" {sign} {amt_str}"));
                    total = Some(next_val);
                    operations += 1;
                    i = next_i;
                    continue;
                }
            }

            // Pattern 2d: fixed amount BEFORE keyword
            if let ProseToken::Number {
                value: amt,
                style: amt_style,
                is_percent: false,
            } = &tokens[i]
            {
                let matched = find_keyword_ahead(&tokens, i + 1, is_additive_keyword)
                    .map(|next_i| (true, next_i))
                    .or_else(|| {
                        find_keyword_ahead(&tokens, i + 1, is_subtractive_keyword)
                            .map(|next_i| (false, next_i))
                    });
                if let Some((is_add, next_i)) = matched {
                    style.merge(*amt_style);
                    let display_style = if amt_style.is_styled() {
                        *amt_style
                    } else {
                        style
                    };
                    let amt_str = format_styled_number(*amt, display_style);
                    let next_val = if is_add {
                        finite(current + *amt).ok()?
                    } else {
                        finite(current - *amt).ok()?
                    };
                    let sign = if is_add { '+' } else { '-' };
                    formula.push_str(&format!(" {sign} {amt_str}"));
                    total = Some(next_val);
                    operations += 1;
                    i = next_i;
                    continue;
                }
            }

            i += 1;
            continue;
        }

        // Looking for the base term (`total` is None):
        // Pattern 1a: <qty> <1..=4 words> (de|a|por|at|of|@) <price> [cada uno|c/u|each|per]
        if let ProseToken::Number {
            value: qty,
            style: qty_style,
            is_percent: false,
        } = &tokens[i]
            && *qty > 0.0
            && !qty_style.has_currency()
        {
            let mut matched_qty_price = None;
            for words in 1..=4usize {
                let prep_idx = i + 1 + words;
                let price_idx = prep_idx + 1;
                if price_idx >= tokens.len() {
                    break;
                }
                let all_words = (i + 1..prep_idx).all(|k| matches!(tokens[k], ProseToken::Word(_)));
                if !all_words {
                    break;
                }
                if is_price_preposition(&tokens[prep_idx])
                    && let ProseToken::Number {
                        value: unit_price,
                        style: unit_style,
                        is_percent: false,
                    } = &tokens[price_idx]
                {
                    let marker_len = per_unit_marker_len(&tokens, price_idx + 1);
                    let is_confident = unit_style.is_styled()
                        || matches!(tokens[prep_idx], ProseToken::At)
                        || marker_len > 0;
                    if is_confident {
                        matched_qty_price =
                            Some((*qty, *unit_price, *unit_style, price_idx + 1 + marker_len));
                        break;
                    }
                }
            }
            if let Some((qty, unit_price, unit_style, next_i)) = matched_qty_price {
                let base = finite(qty * unit_price).ok()?;
                style.merge(unit_style);
                let unit_str = format_styled_number(unit_price, unit_style);
                formula = format!("{} × {unit_str}", format_qty(qty));
                total = Some(base);
                operations += 1;
                i = next_i;
                continue;
            }
        }

        // Pattern 1b: <base_keyword> [de|of|...] <amount>
        if let ProseToken::Word(w) = &tokens[i]
            && is_base_keyword(w)
            && let Some((amt, amt_style, next_i)) = find_amount_ahead(&tokens, i + 1)
        {
            style.merge(amt_style);
            formula = format_styled_number(amt, amt_style);
            total = Some(amt);
            i = next_i;
            continue;
        }

        // Pattern 1c: standalone currency amount (e.g. "$100.000 con 15% de descuento")
        if let ProseToken::Number {
            value: amt,
            style: amt_style,
            is_percent: false,
        } = &tokens[i]
            && amt_style.has_currency()
        {
            style.merge(*amt_style);
            formula = format_styled_number(*amt, *amt_style);
            total = Some(*amt);
            i += 1;
            continue;
        }

        i += 1;
    }

    if operations == 0 {
        return None;
    }
    let raw_value = total?;
    let value = if raw_value.is_finite()
        && raw_value.abs() < 1e15
        && (raw_value - raw_value.round()).abs() < 1e-9
    {
        raw_value.round()
    } else {
        raw_value
    };
    let display = format_styled_number(value, style);
    Some(ProseCalc {
        value,
        expression: formula,
        display,
    })
}
