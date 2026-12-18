# Dendrite

Dendrite is a local-first notebook for Markdown, inline calculations, linked notes, and reactive views. Notes stay in SQLite and can be exported as plain Markdown. Derived views are temporary unless you pin them.

## Quick start

From the repository root, run:

```sh
cargo run --locked -p notes-desktop -- ./dendrite.sqlite3
```

- **Code blocks:** Use **Run** next to a fenced `js`, `javascript`, `bash`, or `sh` block. Editing, opening, and AI actions never run blocks. JavaScript uses a restricted interpreter. Bash is off by default and runs with your account permissions if you enable **Allow Desktop Bash Execution** in Settings.
- **Encrypted file sync:** In Settings, enter the same randomly generated 32-byte key (64 hex digits) on each device. Use **Export Encrypted Sync Bundle** to save a bundle and **Import & Merge Sync Bundle** to merge it into another database. Transfer the key separately and only import from trusted peers. Sync uses last-writer-wins at the note, pinned-view, and edge-list level; it does not merge text line by line. There is no account, relay, or automatic transfer. Bundles include sync history (including earlier versions and deletions), and files are limited to 16 MiB.

## Architecture

The 100% Rust workspace has ten crates: seven layered libraries (domain, evaluation, graph, storage, AI, runner, and sync), the desktop and web apps, and `xtask`. The desktop app uses GPUI and `gpui-component`; the web crate exposes a WASM engine without the native UI or SQLite dependencies.

## Verification

```sh
cargo check --locked --workspace
cargo test --locked --workspace
cargo xtask layers
rustup target add wasm32-unknown-unknown
cargo check --locked --target wasm32-unknown-unknown -p notes-domain -p notes-eval -p notes-graph -p notes-ai -p notes-runner -p notes-sync -p notes-web
cargo clippy --locked --workspace --all-targets

cargo run --locked --release -p notes-graph --example dirty_invalidation
cargo run --locked --release -p notes-storage --example fts5_search
```

See [Product decisions](docs/discovery.md), [Stack comparison](docs/stack-comparison.md), and the [Glossary](GLOSSARY.md).
