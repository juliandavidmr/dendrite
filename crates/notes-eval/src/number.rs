#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NumberFormat {
    pub currency: Option<char>,
    pub thousands_sep: Option<char>,
    pub decimal_sep: Option<char>,
    pub decimals: usize,
    pub leading_plus: bool,
    pub leading_zero_width: Option<usize>,
    pub omit_leading_zero: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParsedNumber {
    pub value: f64,
    pub format: NumberFormat,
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

pub fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

/// Parses plain, currency-prefixed, and thousands-grouped numbers while capturing
/// their surface formatting so edits can round-trip without losing style.
pub fn parse_number(token: &str) -> Option<ParsedNumber> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (currency, after_currency) = match trimmed.chars().next() {
        Some(c @ ('$' | '€' | '£')) => (Some(c), &trimmed[c.len_utf8()..]),
        _ => (None, trimmed),
    };
    let has_currency = currency.is_some();
    let (sign, leading_plus, body) = if let Some(rest) = after_currency.strip_prefix('-') {
        ("-", false, rest)
    } else if let Some(rest) = after_currency.strip_prefix('+') {
        ("+", true, rest)
    } else {
        ("", false, after_currency)
    };
    if body.is_empty()
        || !body
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
    {
        return None;
    }
    let has_dot = body.contains('.');
    let has_comma = body.contains(',');
    let (normalized, thousands_sep, decimal_sep, decimals, whole_part) = match (has_dot, has_comma)
    {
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
            (
                format!("{sign}{}.{frac_part}", int_part.replace(thousands, "")),
                Some(thousands),
                Some(decimal),
                frac_part.len(),
                int_part.replace(thousands, ""),
            )
        }
        (false, true) => {
            if is_grouped_thousands(body, ',') {
                let clean = body.replace(',', "");
                (format!("{sign}{clean}"), Some(','), None, 0, clean)
            } else if body.matches(',').count() == 1 {
                let (int_part, frac_part) = body.split_once(',')?;
                if int_part.is_empty() && frac_part.is_empty() {
                    return None;
                }
                (
                    format!("{sign}{int_part}.{frac_part}"),
                    None,
                    Some(','),
                    frac_part.len(),
                    int_part.to_owned(),
                )
            } else {
                return None;
            }
        }
        (true, false) => {
            let dots = body.matches('.').count();
            if dots > 1 && is_grouped_thousands(body, '.') {
                let clean = body.replace('.', "");
                (format!("{sign}{clean}"), Some('.'), None, 0, clean)
            } else if dots == 1
                && is_grouped_thousands(body, '.')
                && let Some((int_part, frac_part)) = body.split_once('.')
                && !int_part.starts_with('0')
                && (has_currency || frac_part == "000")
            {
                let clean = format!("{int_part}{frac_part}");
                (format!("{sign}{clean}"), Some('.'), None, 0, clean)
            } else if dots == 1 {
                let (int_part, frac_part) = body.split_once('.')?;
                if int_part.is_empty() && frac_part.is_empty() {
                    return None;
                }
                (
                    format!("{sign}{body}"),
                    None,
                    Some('.'),
                    frac_part.len(),
                    int_part.to_owned(),
                )
            } else {
                return None;
            }
        }
        (false, false) => (format!("{sign}{body}"), None, None, 0, body.to_owned()),
    };

    let value = normalized.parse::<f64>().ok().filter(|n| n.is_finite())?;
    let omit_leading_zero = whole_part.is_empty() && decimal_sep.is_some();
    let leading_zero_width =
        (thousands_sep.is_none() && whole_part.starts_with('0') && whole_part.len() > 1)
            .then_some(whole_part.len());

    Some(ParsedNumber {
        value: normalize_zero(value),
        format: NumberFormat {
            currency,
            thousands_sep,
            decimal_sep,
            decimals,
            leading_plus,
            leading_zero_width,
            omit_leading_zero,
        },
    })
}

fn group_digits(digits: &str, sep: char) -> String {
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

/// Formats `value` using `format` without a currency prefix so replacing a
/// numeric token span preserves any leading `$`, `€`, or `£` in place.
pub fn format_number(value: f64, format: NumberFormat) -> String {
    let value = normalize_zero(value);
    if !value.is_finite() {
        return value.to_string();
    }
    let negative = value.is_sign_negative();
    let sign = if negative {
        "-"
    } else if format.leading_plus {
        "+"
    } else {
        ""
    };
    let abs = value.abs();
    let max_precision = format.decimals.max(6);
    let rounded = format!("{abs:.max_precision$}");
    let (raw_whole, raw_frac) = rounded.split_once('.').unwrap_or((&rounded, ""));
    let trimmed_frac = raw_frac.trim_end_matches('0');
    let frac = if trimmed_frac.len() >= format.decimals {
        trimmed_frac.to_owned()
    } else {
        format!("{trimmed_frac:0<width$}", width = format.decimals)
    };

    let whole = if format.omit_leading_zero && raw_whole == "0" {
        String::new()
    } else if let Some(width) = format.leading_zero_width {
        format!("{raw_whole:0>width$}")
    } else if let Some(sep) = format.thousands_sep {
        group_digits(raw_whole, sep)
    } else {
        raw_whole.to_owned()
    };

    if frac.is_empty() {
        format!("{sign}{whole}")
    } else {
        let dec = format.decimal_sep.unwrap_or_else(|| {
            if format.thousands_sep == Some('.') {
                ','
            } else {
                '.'
            }
        });
        format!("{sign}{whole}{dec}{frac}")
    }
}

/// Formats `value` using the numeric style extracted from a display template
/// such as `"$1.770.000"`, `"16.9 meses"`, or `"$120.000 COP"`.
pub fn format_like_template(value: f64, template: &str) -> String {
    let value = normalize_zero(value);
    let Some(first_digit) = template.find(|c: char| c.is_ascii_digit()) else {
        return format_number(value, NumberFormat::default());
    };
    let Some(last_digit) = template.rfind(|c: char| c.is_ascii_digit()) else {
        return format_number(value, NumberFormat::default());
    };
    let numeric_span = &template[first_digit..=last_digit];
    let mut format = parse_number(numeric_span)
        .map(|parsed| parsed.format)
        .unwrap_or_default();
    let raw_prefix = &template[..first_digit];
    let prefix = raw_prefix.trim_start_matches('-').trim_end_matches('-');
    let suffix = &template[last_digit + 1..];

    // If the template had a currency prefix before the digits (e.g. "$820.000"),
    // ensure dot-grouped thousands without decimals are preserved even though
    // `numeric_span` omitted the `$`.
    if prefix.ends_with(['$', '€', '£'])
        && format.thousands_sep.is_none()
        && format.decimal_sep == Some('.')
        && is_grouped_thousands(numeric_span, '.')
        && !numeric_span.starts_with('0')
    {
        format.thousands_sep = Some('.');
        format.decimal_sep = None;
        format.decimals = 0;
    }

    let formatted = if format.decimals > 0 {
        let negative = value.is_sign_negative();
        let sign = if negative { "-" } else { "" };
        let abs = value.abs();
        let rounded = format!("{abs:.width$}", width = format.decimals);
        let (whole, frac) = rounded.split_once('.').unwrap_or((&rounded, ""));
        let grouped = match format.thousands_sep {
            Some(sep) => group_digits(whole, sep),
            None => whole.to_owned(),
        };
        let dec = format.decimal_sep.unwrap_or('.');
        format!("{sign}{grouped}{dec}{frac}")
    } else {
        format_number(value.round(), format)
    };

    if let Some(rest) = formatted.strip_prefix('-') {
        format!("-{prefix}{rest}{suffix}")
    } else {
        format!("{prefix}{formatted}{suffix}")
    }
}

/// Chooses a magnitude-aware increment step for inline `−` / `+` adjustments.
pub fn smart_step(value: f64, format: NumberFormat) -> f64 {
    let abs = value.abs();
    if abs >= 100_000.0 {
        10_000.0
    } else if abs >= 10_000.0 {
        1_000.0
    } else if abs >= 1_000.0 {
        100.0
    } else if abs > 0.0 && abs < 1.0 && format.decimals >= 2 {
        0.05
    } else if abs > 0.0 && abs < 1.0 && format.decimals == 1 {
        0.1
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_thousands_and_decimals() {
        let rent = parse_number("$820.000").unwrap();
        assert_eq!(rent.value, 820_000.0);
        assert_eq!(rent.format.currency, Some('$'));
        assert_eq!(rent.format.thousands_sep, Some('.'));
        assert_eq!(rent.format.decimals, 0);
        assert_eq!(format_number(750_000.0, rent.format), "750.000");

        let million = parse_number("1.200.000").unwrap();
        assert_eq!(million.value, 1_200_000.0);
        assert_eq!(format_number(1_350_000.0, million.format), "1.350.000");

        let eu = parse_number("1.234,56").unwrap();
        assert_eq!(eu.value, 1_234.56);
        assert_eq!(format_number(2_000.5, eu.format), "2.000,50");

        let us = parse_number("1,234.56").unwrap();
        assert_eq!(us.value, 1_234.56);
        assert_eq!(format_number(2_000.5, us.format), "2,000.50");

        let flour = parse_number("1.2").unwrap();
        assert_eq!(flour.value, 1.2);
        assert_eq!(format_number(1.2 - 1.0, flour.format), "0.2");

        let hydration = parse_number("0.65").unwrap();
        assert_eq!(hydration.value, 0.65);
        assert_eq!(format_number(0.70, hydration.format), "0.70");

        let zero = parse_number("€07.50").unwrap();
        assert_eq!(zero.value, 7.5);
        assert_eq!(format_number(8.25, zero.format), "08.25");
        assert_eq!(format_number(-0.0, NumberFormat::default()), "0");
    }

    #[test]
    fn format_like_template_preserves_grouping_and_precision() {
        assert_eq!(
            format_like_template(1_850_000.0, "$1.770.000"),
            "$1.850.000"
        );
        assert_eq!(format_like_template(16.94915, "16.9 meses"), "16.9 meses");
        assert_eq!(
            format_like_template(125_000.0, "$120.000 COP"),
            "$125.000 COP"
        );
        assert_eq!(format_like_template(-500.0, "$1.000"), "-$500");
        assert_eq!(format_like_template(1_250.0, "$1.250"), "$1.250");
    }

    #[test]
    fn smart_step_matches_magnitude_and_decimal_precision() {
        let rent = parse_number("$820.000").unwrap();
        assert_eq!(smart_step(rent.value, rent.format), 10_000.0);
        let hydration = parse_number("0.65").unwrap();
        assert_eq!(smart_step(hydration.value, hydration.format), 0.05);
        let half = parse_number("0.5").unwrap();
        assert_eq!(smart_step(half.value, half.format), 0.1);
        let flour = parse_number("1.2").unwrap();
        assert_eq!(smart_step(flour.value, flour.format), 1.0);
        let portions = parse_number("4").unwrap();
        assert_eq!(smart_step(portions.value, portions.format), 1.0);
        let salt = parse_number("24").unwrap();
        assert_eq!(smart_step(salt.value, salt.format), 1.0);
        assert_eq!(smart_step(15_000.0, NumberFormat::default()), 1_000.0);
        assert_eq!(smart_step(1_500.0, NumberFormat::default()), 100.0);
    }
}
