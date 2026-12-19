//! Calculation results in the reader's number format (on macOS, System Settings › Language &
//! Region › Number format), so 5160.5 reads "5.160,5" in Colombia and "5,160.5" in the US.

use std::{borrow::Cow, sync::OnceLock};

/// Results never show more decimals than this; longer ones are rounded for display.
const MAX_FRACTION_DIGITS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NumberSymbols {
    pub decimal: String,
    /// Empty when the system format turns grouping off.
    pub group: String,
    pub group_size: usize,
    /// Whether four-digit integers are grouped ("1.000") or left alone ("1000", as in Spain).
    pub group_four_digits: bool,
}

/// `display` in the system number format when it is a plain number; anything else (currency,
/// units, text, values already styled after the note) comes back unchanged.
pub(crate) fn localize(display: &str) -> Cow<'_, str> {
    match NumberSymbols::system() {
        Some(symbols) => symbols.format_plain(display),
        None => Cow::Borrowed(display),
    }
}

impl NumberSymbols {
    /// The current user's symbols, read once; `None` where the platform is not supported yet,
    /// which leaves results exactly as computed.
    pub fn system() -> Option<&'static Self> {
        static SYMBOLS: OnceLock<Option<NumberSymbols>> = OnceLock::new();
        SYMBOLS.get_or_init(read_system).as_ref()
    }

    /// Re-renders a plain number ("5160", "-12.5", as the evaluator prints them) with these
    /// symbols. Anything that is not a plain number is returned untouched.
    pub fn format_plain<'a>(&self, display: &'a str) -> Cow<'a, str> {
        let trimmed = display.trim();
        let (negative, unsigned) = match trimmed.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, trimmed),
        };
        let (int, frac) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
        if int.is_empty()
            || !digits(int)
            || !digits(frac)
            || (unsigned.contains('.') && frac.is_empty())
        {
            return Cow::Borrowed(display);
        }
        let rounded;
        let (int, frac) = if frac.len() > MAX_FRACTION_DIGITS {
            let Ok(value) = unsigned.parse::<f64>() else {
                return Cow::Borrowed(display);
            };
            rounded = format!("{value:.MAX_FRACTION_DIGITS$}");
            let (int, frac) = rounded.split_once('.').unwrap_or((&rounded, ""));
            (int, frac.trim_end_matches('0'))
        } else {
            (int, frac)
        };

        let mut out = String::with_capacity(display.len() + 4);
        if negative {
            out.push('-');
        }
        let grouped = !self.group.is_empty()
            && self.group_size > 0
            && (int.len() > self.group_size + 1
                || (int.len() > self.group_size && self.group_four_digits));
        for (index, digit) in int.chars().enumerate() {
            let remaining = int.len() - index;
            if grouped && index > 0 && remaining % self.group_size == 0 {
                out.push_str(&self.group);
            }
            out.push(digit);
        }
        if !frac.is_empty() {
            out.push_str(&self.decimal);
            out.push_str(frac);
        }
        Cow::Owned(out)
    }
}

#[cfg(target_os = "macos")]
fn read_system() -> Option<NumberSymbols> {
    use core_foundation::{
        base::TCFType,
        number::CFNumber,
        string::{CFString, CFStringRef},
    };
    use core_foundation_sys::{
        base::{CFRelease, CFTypeRef, kCFAllocatorDefault},
        locale::CFLocaleCopyCurrent,
        number::CFNumberRef,
        number_formatter::{
            CFNumberFormatterCopyProperty, CFNumberFormatterCreate,
            CFNumberFormatterCreateStringWithNumber, kCFNumberFormatterDecimalSeparator,
            kCFNumberFormatterDecimalStyle, kCFNumberFormatterGroupingSeparator,
            kCFNumberFormatterGroupingSize,
        },
    };

    // SAFETY: every Core Foundation object created here is either wrapped under the create
    // rule (released on drop) or released explicitly before returning.
    unsafe {
        let locale = CFLocaleCopyCurrent();
        if locale.is_null() {
            return None;
        }
        let formatter =
            CFNumberFormatterCreate(kCFAllocatorDefault, locale, kCFNumberFormatterDecimalStyle);
        CFRelease(locale as CFTypeRef);
        if formatter.is_null() {
            return None;
        }
        let text = |key| {
            let value = CFNumberFormatterCopyProperty(formatter, key);
            (!value.is_null())
                .then(|| CFString::wrap_under_create_rule(value as CFStringRef).to_string())
        };
        let decimal = text(kCFNumberFormatterDecimalSeparator);
        let group = text(kCFNumberFormatterGroupingSeparator).unwrap_or_default();
        let size = CFNumberFormatterCopyProperty(formatter, kCFNumberFormatterGroupingSize);
        let group_size = if size.is_null() {
            3
        } else {
            CFNumber::wrap_under_create_rule(size as CFNumberRef)
                .to_i64()
                .unwrap_or(3)
        };
        let thousand = CFNumber::from(1000i32);
        let sample = CFNumberFormatterCreateStringWithNumber(
            kCFAllocatorDefault,
            formatter,
            thousand.as_concrete_TypeRef(),
        );
        let sample = if sample.is_null() {
            String::new()
        } else {
            CFString::wrap_under_create_rule(sample).to_string()
        };
        CFRelease(formatter as CFTypeRef);
        Some(NumberSymbols {
            group_four_digits: !group.is_empty() && sample.contains(group.as_str()),
            decimal: decimal.filter(|decimal| !decimal.is_empty())?,
            group,
            group_size: group_size.clamp(1, 9) as usize,
        })
    }
}

#[cfg(not(target_os = "macos"))]
fn read_system() -> Option<NumberSymbols> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbols(decimal: &str, group: &str, group_four_digits: bool) -> NumberSymbols {
        NumberSymbols {
            decimal: decimal.into(),
            group: group.into(),
            group_size: 3,
            group_four_digits,
        }
    }

    #[test]
    fn plain_numbers_take_the_system_separators() {
        let colombia = symbols(",", ".", true);
        assert_eq!(colombia.format_plain("5160"), "5.160");
        assert_eq!(colombia.format_plain("1234567.25"), "1.234.567,25");
        assert_eq!(colombia.format_plain("-12.5"), "-12,5");
        assert_eq!(colombia.format_plain("170"), "170");
        let us = symbols(".", ",", true);
        assert_eq!(us.format_plain("5160"), "5,160");
        assert_eq!(us.format_plain("1234567.25"), "1,234,567.25");
    }

    #[test]
    fn four_digit_grouping_and_disabled_grouping_follow_the_locale() {
        let spain = symbols(",", ".", false);
        assert_eq!(spain.format_plain("5160"), "5160");
        assert_eq!(spain.format_plain("51600"), "51.600");
        let no_groups = symbols(",", "", false);
        assert_eq!(no_groups.format_plain("1234567.5"), "1234567,5");
    }

    #[test]
    fn long_fractions_round_and_non_numbers_stay_as_they_are() {
        let colombia = symbols(",", ".", true);
        assert_eq!(colombia.format_plain("0.30000000000000004"), "0,3");
        assert_eq!(colombia.format_plain("2.6666666666666665"), "2,666667");
        for unchanged in [
            "$1.770.000",
            "12 kg",
            "Updating…",
            "1e10",
            "1.",
            ".5",
            "",
            "abc",
        ] {
            assert_eq!(colombia.format_plain(unchanged), unchanged);
        }
    }
}
