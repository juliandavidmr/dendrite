//! Interface translations for the Dendrite apps (English and Spanish).
//!
//! Texts live in `locales/*.yml` (rust-i18n `_version: 2`: every key lists all languages).
//! Look them up with [`t!`] and, for counts, [`tn!`]:
//!
//! ```
//! use notes_i18n::t;
//! notes_i18n::set_language(notes_i18n::Language::Es);
//! assert_eq!(t!("common.cancel"), "Cancelar");
//! assert_eq!(t!("language.es"), "Español");
//! ```
//!
//! The current language is global for the process and shared with every other crate that
//! uses rust-i18n (gpui-component's own widgets follow it too).
//!
//! rust-i18n's own `t!` only resolves keys of the crate that calls it, so other crates must
//! use the macros exported here instead.

use std::sync::atomic::{AtomicU8, Ordering};

rust_i18n::i18n!("locales", fallback = "en");

/// A supported interface language.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Language {
    #[default]
    En,
    Es,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::Es];

    /// BCP 47 code used as the rust-i18n locale.
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Es => "es",
        }
    }

    /// Maps any locale tag ("es", "es-CO", "es_ES.UTF-8", "en-US", …) to a supported
    /// language; `None` for languages without a translation.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Language::En),
            "es" => Some(Language::Es),
            _ => None,
        }
    }

    /// The language's own name ("English", "Español"), for pickers.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Es => "Español",
        }
    }
}

/// The user's choice: follow the operating system or force a language.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LanguagePreference {
    #[default]
    System,
    Fixed(Language),
}

impl LanguagePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            LanguagePreference::System => "system",
            LanguagePreference::Fixed(language) => language.code(),
        }
    }

    /// Lenient parser: anything unknown means `System`.
    pub fn parse(text: &str) -> Self {
        match text {
            "system" => LanguagePreference::System,
            other => Language::from_tag(other)
                .map(LanguagePreference::Fixed)
                .unwrap_or(LanguagePreference::System),
        }
    }

    pub fn resolve(self) -> Language {
        match self {
            LanguagePreference::System => system_language(),
            LanguagePreference::Fixed(language) => language,
        }
    }
}

static PREFERENCE: AtomicU8 = AtomicU8::new(0);

/// Stores the user's choice and switches to the language it resolves to.
pub fn set_preference(preference: LanguagePreference) {
    let value = match preference {
        LanguagePreference::System => 0,
        LanguagePreference::Fixed(Language::En) => 1,
        LanguagePreference::Fixed(Language::Es) => 2,
    };
    PREFERENCE.store(value, Ordering::Relaxed);
    set_language(preference.resolve());
}

/// The last choice given to [`set_preference`] (`System` until then).
pub fn preference() -> LanguagePreference {
    match PREFERENCE.load(Ordering::Relaxed) {
        1 => LanguagePreference::Fixed(Language::En),
        2 => LanguagePreference::Fixed(Language::Es),
        _ => LanguagePreference::System,
    }
}

/// The first supported language among the OS preferred languages, English otherwise.
pub fn system_language() -> Language {
    sys_locale::get_locales()
        .find_map(|tag| Language::from_tag(&tag))
        .unwrap_or_default()
}

/// Switches the interface language for the whole process. UIs must re-render afterwards.
pub fn set_language(language: Language) {
    rust_i18n::set_locale(language.code());
}

/// The language texts are currently looked up in.
pub fn language() -> Language {
    Language::from_tag(&rust_i18n::locale()).unwrap_or_default()
}

/// Every supported locale that has at least one text.
pub fn available_locales() -> Vec<&'static str> {
    _rust_i18n_available_locales()
}

#[doc(hidden)]
pub fn __translate(key: &'static str) -> Cow<'static, str> {
    _rust_i18n_translate(&rust_i18n::locale(), key)
}

#[doc(hidden)]
pub fn __translate_with(key: &'static str, args: &[(&str, String)]) -> String {
    let mut text = __translate(key).into_owned();
    for (name, value) in args {
        text = text.replace(&format!("%{{{name}}}"), value);
    }
    text
}

#[doc(hidden)]
pub fn __plural_key(one: &'static str, other: &'static str, count: i64) -> &'static str {
    // English and Spanish share the same rule: exactly one is singular.
    if count == 1 { one } else { other }
}

/// Translated text for `key` in the current language, as a `String`.
///
/// Placeholders written `%{name}` in the YAML are filled from `name = value` arguments
/// (any `Display` value): `t!("trash.deleted", title = note.title)`.
/// A missing key renders as `<locale>.<key>`; the crate's tests reject missing keys.
#[macro_export]
macro_rules! t {
    ($key:literal $(,)?) => {
        $crate::__translate($key).into_owned()
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::__translate_with(
            $key,
            &[$((stringify!($name), ::std::string::ToString::to_string(&$value))),+],
        )
    };
}

/// Count-dependent text: looks up `<key>.one` when `count == 1`, `<key>.other` otherwise,
/// and fills `%{count}` plus any extra `name = value` arguments.
///
/// `tn!("sidebar.notes", count = notes.len())`
#[macro_export]
macro_rules! tn {
    ($key:literal, count = $count:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let count = $count;
        $crate::__translate_with(
            $crate::__plural_key(concat!($key, ".one"), concat!($key, ".other"), count as i64),
            &[
                ("count", ::std::string::ToString::to_string(&count)),
                $((stringify!($name), ::std::string::ToString::to_string(&$value))),*
            ],
        )
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_locale_tags_and_preferences() {
        assert_eq!(Language::from_tag("es-CO"), Some(Language::Es));
        assert_eq!(Language::from_tag("es_ES.UTF-8"), Some(Language::Es));
        assert_eq!(Language::from_tag("EN-us"), Some(Language::En));
        assert_eq!(Language::from_tag("fr-FR"), None);
        assert_eq!(
            LanguagePreference::parse("es"),
            LanguagePreference::Fixed(Language::Es)
        );
        assert_eq!(
            LanguagePreference::parse("garbage"),
            LanguagePreference::System
        );
        for preference in [
            LanguagePreference::System,
            LanguagePreference::Fixed(Language::En),
            LanguagePreference::Fixed(Language::Es),
        ] {
            assert_eq!(LanguagePreference::parse(preference.as_str()), preference);
        }
    }

    #[test]
    fn translates_interpolates_and_pluralizes_per_language() {
        // One test so the global locale is not raced by parallel tests.
        set_language(Language::Es);
        assert_eq!(language(), Language::Es);
        assert_eq!(t!("common.cancel"), "Cancelar");
        assert_eq!(
            __translate_with("common.cancel", &[("unused", "x".into())]),
            "Cancelar"
        );
        set_language(Language::En);
        assert_eq!(t!("common.cancel"), "Cancel");
        assert_eq!(__plural_key("a.one", "a.other", 1), "a.one");
        assert_eq!(__plural_key("a.one", "a.other", 0), "a.other");
        assert_eq!(__plural_key("a.one", "a.other", 2), "a.other");
        let mut locales = available_locales();
        locales.sort();
        assert_eq!(locales, ["en", "es"]);
    }
}
