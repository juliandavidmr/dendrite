//! Guards the translation catalog: every key has English and Spanish with the same
//! placeholders, and every `t!`/`tn!` key used by the apps exists.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const LANGUAGES: [&str; 2] = ["en", "es"];

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// key -> (file, locale -> text)
fn catalog() -> BTreeMap<String, (String, BTreeMap<String, String>)> {
    let mut keys = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir(crate_dir().join("locales"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "yml"))
        .collect();
    files.sort();
    for path in files {
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = fs::read_to_string(&path).unwrap();
        let doc: serde_yaml::Mapping = serde_yaml::from_str(&text)
            .unwrap_or_else(|error| panic!("{file} is not valid YAML: {error}"));
        for (key, value) in doc {
            let key = key.as_str().expect("keys are strings").to_owned();
            if key == "_version" {
                continue;
            }
            let texts = value
                .as_mapping()
                .unwrap_or_else(|| panic!("{file}: {key} must map locales to texts"))
                .iter()
                .map(|(locale, text)| {
                    let text = text
                        .as_str()
                        .unwrap_or_else(|| panic!("{file}: {key} text must be a string"));
                    (locale.as_str().unwrap().to_owned(), text.to_owned())
                })
                .collect();
            if let Some((other, _)) = keys.insert(key.clone(), (file.clone(), texts)) {
                panic!("{key} is defined in both {other} and {file}");
            }
        }
    }
    keys
}

fn placeholders(text: &str) -> BTreeSet<&str> {
    text.match_indices("%{")
        .filter_map(|(start, _)| {
            let rest = &text[start + 2..];
            rest.find('}').map(|end| &rest[..end])
        })
        .collect()
}

#[test]
fn every_key_has_english_and_spanish_with_matching_placeholders() {
    let mut problems = Vec::new();
    for (key, (file, texts)) in catalog() {
        let locales: BTreeSet<_> = texts.keys().map(String::as_str).collect();
        if locales != BTreeSet::from(LANGUAGES) {
            problems.push(format!("{file}: {key} has locales {locales:?}"));
            continue;
        }
        if texts.values().any(|text| text.trim().is_empty()) {
            problems.push(format!("{file}: {key} has an empty text"));
        }
        if placeholders(&texts["en"]) != placeholders(&texts["es"]) {
            problems.push(format!(
                "{file}: {key} placeholders differ between en and es"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Keys passed as the first literal of `t!(` / `tn!(` calls (possibly on the next line).
fn used_keys(source: &str) -> Vec<(bool, String)> {
    let mut keys = Vec::new();
    for (macro_name, plural) in [("t!(", false), ("tn!(", true)] {
        for (start, _) in source.match_indices(macro_name) {
            let before = source[..start].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue; // e.g. `format!(`, `print!(`
            }
            let rest = source[start + macro_name.len()..].trim_start();
            if let Some(rest) = rest.strip_prefix('"')
                && let Some(end) = rest.find('"')
            {
                keys.push((plural, rest[..end].to_owned()));
            }
        }
    }
    keys
}

#[test]
fn every_key_used_by_the_apps_exists() {
    let catalog = catalog();
    let workspace = crate_dir().join("../..");
    let mut files = Vec::new();
    for dir in ["apps", "crates"] {
        rust_files(&workspace.join(dir), &mut files);
    }
    let mut missing = BTreeSet::new();
    for path in files {
        if path.starts_with(crate_dir()) {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        for (plural, key) in used_keys(&source) {
            let wanted = if plural {
                vec![format!("{key}.one"), format!("{key}.other")]
            } else {
                vec![key]
            };
            for key in wanted {
                if !catalog.contains_key(&key) {
                    missing.insert(format!("{}: {key}", path.display()));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing keys:\n{}",
        missing.into_iter().collect::<Vec<_>>().join("\n")
    );
}
