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

fn allowed(
    package: &str,
) -> Option<(
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
)> {
    Some(match package {
        "notes-domain" => ("crates/notes-domain", &[], &["serde", "uuid"]),
        "notes-eval" => ("crates/notes-eval", &["notes-domain"], &[]),
        "notes-graph" => ("crates/notes-graph", &["notes-domain"], &[]),
        "notes-storage" => (
            "crates/notes-storage",
            &["notes-domain"],
            &["imagesize", "rusqlite", "serde_json", "sha2"],
        ),
        "notes-ai" => (
            "crates/notes-ai",
            &["notes-domain", "notes-eval"],
            &["serde", "serde_json"],
        ),
        "notes-runner" => ("crates/notes-runner", &["notes-domain"], &["serde_json"]),
        "notes-sync" => (
            "crates/notes-sync",
            &["notes-domain"],
            &["serde", "serde_json", "uuid"],
        ),
        "notes-context" => ("crates/notes-context", &[], &["serde", "serde_json"]),
        "notes-i18n" => (
            "crates/notes-i18n",
            &[],
            &["rust-i18n", "serde_yaml", "sys-locale"],
        ),
        "notes-desktop" => (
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
        "notes-web" => (
            "apps/web",
            &["notes-domain", "notes-eval", "notes-graph"],
            &[],
        ),
        "xtask" => ("xtask", &[], &["serde", "serde_json"]),
        _ => return None,
    })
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
    for package in &metadata.packages {
        let Some((dir, internal, external)) = allowed(&package.name) else {
            return Err(format!("No layer rules for {}", package.name).into());
        };
        if package.manifest_path != metadata.workspace_root.join(dir).join("Cargo.toml") {
            return Err(format!("{} must live in {dir}", package.name).into());
        }
        for dep in &package.dependencies {
            let accepted = match &dep.path {
                Some(path) => {
                    internal.contains(&dep.name.as_str())
                        && allowed(&dep.name)
                            .is_some_and(|(dir, _, _)| *path == metadata.workspace_root.join(dir))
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
    if metadata.packages.len() != 12 {
        return Err("Expected twelve workspace packages".into());
    }
    println!(
        "Layer boundaries valid ({} packages)",
        metadata.packages.len()
    );
    Ok(())
}
