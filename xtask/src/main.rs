use std::{error::Error, path::PathBuf, process::Command};

use serde::Deserialize;

#[derive(Deserialize)]
struct Metadata {
    workspace_root: PathBuf,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    path: Option<PathBuf>,
    source: Option<String>,
}

type Layer = (
    &'static str,            // package
    &'static str,            // workspace-relative directory
    &'static [&'static str], // internal dependencies
    &'static [&'static str], // crates.io dependencies
);

const LAYERS: &[Layer] = &[
    (
        "notes-domain",
        "crates/notes-domain",
        &[],
        &["serde", "uuid"],
    ),
    ("notes-eval", "crates/notes-eval", &["notes-domain"], &[]),
    ("notes-graph", "crates/notes-graph", &["notes-domain"], &[]),
    (
        "notes-storage",
        "crates/notes-storage",
        &["notes-domain"],
        &["imagesize", "rusqlite", "serde_json", "sha2"],
    ),
    (
        "notes-ai",
        "crates/notes-ai",
        &["notes-domain", "notes-eval"],
        &["serde", "serde_json"],
    ),
    (
        "notes-runner",
        "crates/notes-runner",
        &["notes-domain"],
        &["serde_json"],
    ),
    (
        "notes-sync",
        "crates/notes-sync",
        &["notes-domain"],
        &["serde", "serde_json", "uuid"],
    ),
    (
        "notes-context",
        "crates/notes-context",
        &[],
        &["serde", "serde_json"],
    ),
    (
        "notes-i18n",
        "crates/notes-i18n",
        &[],
        &["rust-i18n", "serde_yaml", "sys-locale"],
    ),
    (
        "notes-ocr",
        "crates/notes-ocr",
        &[],
        &[
            "image",
            "objc2",
            "objc2-core-foundation",
            "objc2-foundation",
            "objc2-vision",
            "ocrs",
            "rten",
            "serde",
            "serde_json",
            "sha2",
        ],
    ),
    (
        "notes-desktop",
        "apps/desktop",
        &[
            "notes-domain",
            "notes-eval",
            "notes-graph",
            "notes-storage",
            "notes-ai",
            "notes-runner",
            "notes-sync",
            "notes-context",
            "notes-i18n",
            "notes-ocr",
        ],
        &[
            "core-foundation",
            "core-foundation-sys",
            "gpui",
            "gpui-component",
            "serde",
            "serde_json",
            "uuid",
        ],
    ),
    (
        "notes-web",
        "apps/web",
        &["notes-domain", "notes-eval", "notes-graph"],
        &[],
    ),
    ("xtask", "xtask", &[], &["serde", "serde_json"]),
];

fn allowed(package: &str) -> Option<&'static Layer> {
    LAYERS.iter().find(|(name, _, _, _)| *name == package)
}

fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().skip(1).ne(["layers"]) {
        return Err("Usage: cargo xtask layers".into());
    }

    let metadata = Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()?;
    if !metadata.status.success() {
        return Err(String::from_utf8_lossy(&metadata.stderr)
            .into_owned()
            .into());
    }
    let metadata: Metadata = serde_json::from_slice(&metadata.stdout)?;
    validate_layers(&metadata)?;
    println!(
        "Layer boundaries valid ({} packages)",
        metadata.packages.len()
    );
    Ok(())
}

fn validate_layers(metadata: &Metadata) -> Result<(), Box<dyn Error>> {
    for package in &metadata.packages {
        let Some((_, dir, internal, external)) = allowed(&package.name) else {
            return Err(format!("No layer rules for {}", package.name).into());
        };
        if package.manifest_path != metadata.workspace_root.join(dir).join("Cargo.toml") {
            return Err(format!("{} must live in {dir}", package.name).into());
        }
        for dep in &package.dependencies {
            let accepted = match &dep.path {
                Some(path) => {
                    internal.contains(&dep.name.as_str())
                        && allowed(&dep.name).is_some_and(|(_, dir, _, _)| {
                            *path == metadata.workspace_root.join(dir)
                        })
                }
                None => {
                    external.contains(&dep.name.as_str())
                        && dep.source.as_deref()
                            == Some("registry+https://github.com/rust-lang/crates.io-index")
                }
            };
            if !accepted {
                return Err(format!("Layer violation: {} -> {}", package.name, dep.name).into());
            }
        }
    }
    for &(name, _, _, _) in LAYERS {
        if !metadata.packages.iter().any(|package| package.name == name) {
            return Err(format!("Missing workspace package: {name}").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Metadata {
        let workspace_root = PathBuf::from("/workspace");
        let packages = LAYERS
            .iter()
            .map(|&(name, dir, _, _)| Package {
                name: name.into(),
                manifest_path: workspace_root.join(dir).join("Cargo.toml"),
                dependencies: vec![],
            })
            .collect();
        Metadata {
            workspace_root,
            packages,
        }
    }

    #[test]
    fn ocr_is_allowed_on_desktop_but_not_on_web() {
        let mut metadata = workspace();
        for (consumer, allowed) in [("notes-desktop", true), ("notes-web", false)] {
            let package = metadata
                .packages
                .iter_mut()
                .find(|package| package.name == consumer)
                .unwrap();
            package.dependencies.push(Dependency {
                name: "notes-ocr".into(),
                path: Some(metadata.workspace_root.join("crates/notes-ocr")),
                source: None,
            });
            let result = validate_layers(&metadata);
            if allowed {
                result.unwrap();
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "Layer violation: notes-web -> notes-ocr"
                );
            }
        }
    }

    #[test]
    fn rejects_unknown_workspace_packages() {
        let mut metadata = workspace();
        metadata.packages.push(Package {
            name: "notes-unregistered".into(),
            manifest_path: metadata
                .workspace_root
                .join("crates/notes-unregistered/Cargo.toml"),
            dependencies: vec![],
        });
        assert_eq!(
            validate_layers(&metadata).unwrap_err().to_string(),
            "No layer rules for notes-unregistered",
        );
    }

    #[test]
    fn rejects_missing_workspace_packages_by_name() {
        let mut metadata = workspace();
        metadata
            .packages
            .retain(|package| package.name != "notes-ocr");
        assert_eq!(
            validate_layers(&metadata).unwrap_err().to_string(),
            "Missing workspace package: notes-ocr",
        );
    }
}
