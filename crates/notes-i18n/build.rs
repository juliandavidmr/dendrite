//! `rust_i18n::i18n!` embeds `locales/*.yml` at compile time but does not tell cargo,
//! so edited or new translations would be ignored until an unrelated change.
fn main() {
    println!("cargo:rerun-if-changed=locales");
    if let Ok(entries) = std::fs::read_dir("locales") {
        for entry in entries.flatten() {
            println!("cargo:rerun-if-changed={}", entry.path().display());
        }
    }
}
