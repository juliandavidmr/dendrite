# Dendrite

Dendrite is a local-first notebook for Markdown, inline calculations, linked notes, and reactive views. Notes stay in SQLite and can be exported as plain Markdown. Derived views are temporary unless you pin them.

## Quick start

From the repository root, run:

```sh
cargo run --locked -p notes-desktop -- ./dendrite.sqlite3
```

- **Code blocks:** Use **Run** next to a fenced `js`, `javascript`, `bash`, or `sh` block. Editing, opening, and AI actions never run blocks. JavaScript uses a restricted interpreter. Bash is off by default and runs with your account permissions if you enable **Allow Desktop Bash Execution** in Settings.
- **Encrypted file sync:** In Settings, enter the same randomly generated 32-byte key (64 hex digits) on each device. Use **Export Encrypted Sync Bundle** to save a bundle and **Import & Merge Sync Bundle** to merge it into another database. Transfer the key separately and only import from trusted peers. Sync uses last-writer-wins at the note, pinned-view, and edge-list level; it does not merge text line by line. There is no account, relay, or automatic transfer. Bundles include sync history (including earlier versions and deletions), and files are limited to 16 MiB.

## Writing on desktop

- In an empty note, choose **Try an interactive note** to open a separate recipe with a live calculation. No AI setup is required.
- Select text for **Bold**, **Link**, **Heading**, or **Checklist** actions. Markdown stays editable. Enter continues lists; Enter on an empty item exits the list. Click a checkbox to toggle it.
- Use **Show outline** in notes with headings to jump between sections. **Go to source** on a result or a view jumps to its source line when one is known.

## Live views on desktop

Write a named number such as `Nights: 5` or `Price: $120.00`. Place the caret on its line to adjust it with **−** or **+**, or choose **Edit** to enter a specific value. Use **Ask Dendrite** to create a view or open a pinned one. The card appears below the text. **Collapse** keeps a live summary; **Hide** leaves a **Show view** button.

- **Live**: a slider linked to a unique number updates the original text on release. Typing a new number updates the view. Formulas, duplicate names, and code blocks are not writable inputs. Unlinked sliders only affect the view.
- **What if**: preview numeric changes without writing to the note. **Apply** writes the changes listed under **Will apply**; **Discard** drops them. **Result preview** shows how metrics respond without storing their calculated values. Editing the source or leaving the note cancels the preview. **Apply** outside the scenario controls is different: it appends a snapshot of the results.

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

## Releases & Packaging

Dendrite uses manual SemVer releases via `.github/workflows/release.yml`:

1. Bump `[workspace.package] version` in `Cargo.toml` (and run `cargo update --workspace` so `Cargo.lock` stays in sync), commit, and push to `master`.
2. Push a version tag (`git tag v0.1.0 && git push origin v0.1.0`) or create a GitHub Release with a `v*` tag. The workflow builds native installers across macOS (Apple Silicon and Intel `.dmg`), Windows (`.exe` NSIS and `.msi`), and Linux (`.deb` and `.AppImage`), attaches `SHA256SUMS.txt`, and publishes the release.
3. `workflow_dispatch` is also supported: pass an existing `tag` to rebuild and attach installers to that release, or leave `tag` empty for a packaging dry run without publishing.

When launched without a CLI database path, the installed desktop app stores its SQLite database in the OS data directory (and creates the directory automatically):

- **macOS:** `~/Library/Application Support/Dendrite/dendrite.sqlite3`
- **Windows:** `%APPDATA%\Dendrite\dendrite.sqlite3`
- **Linux:** `$XDG_DATA_HOME/dendrite/dendrite.sqlite3` (or `~/.local/share/dendrite/dendrite.sqlite3`)

Passing an explicit database path (`notes-desktop ./dendrite.sqlite3`) overrides the default location. Release installers are initially unsigned, so macOS Gatekeeper and Windows SmartScreen may show warnings until code-signing certificates and notarization secrets are configured.

See [Product decisions](docs/discovery.md), [Stack comparison](docs/stack-comparison.md), and the [Glossary](GLOSSARY.md).
