# Dendrite

**Notes that think with you.** Dendrite reads what you write, understands the context, and acts on it: it does the math, answers your questions in place, and turns plain text into live tools. It runs on the AI you already use: Claude, Codex, AGY, OpenCode, and more.

Write a recipe and get a dough calculator. Write a budget and get a runway simulator. Write a question and see the answer next to it. Often, you don't even have to ask.

![Dendrite desktop app: a pizza recipe note with live calculations and an AI-built dough calculator](docs/screenshot.png)

*Write plain notes. Ask in one sentence. Get a live calculator wired back to your text.*

## Why Dendrite

- **Proactive, not prompted.** Dendrite analyzes each note as you write and suggests what would help: a total, a breakdown, a chart, a simulator. Questions like *"How much flour do I need?"* get answered inline.
- **Context-aware.** It reads numbers, units, percentages, and prose like *"3 items at $45 each with 15% off"*, and keeps every result in sync when the note changes.
- **Your AI, your tools.** Plug in the CLI you already have installed and signed in (Claude, Codex, AGY, OpenCode, Grok) or use an API key for OpenAI, Anthropic, Gemini, or a local Ollama model. You don't need a new account.
- **Notes become tools.** One sentence turns a note into a table, chart, checklist, or simulator. Sliders write back to your text, so the note stays the single source of truth.
- **Yours, on your machine.** Notes live in a local SQLite database, export to plain Markdown, and sync between devices only through encrypted bundles you move yourself.

## Features

1. **Inline answers** — Results appear next to the line that asks for them, whether it's a formula like `total / 2 =`, a list, or a question in plain words.
2. **Proactive suggestions** — Dendrite proposes useful views for each note without being asked.
3. **Interactive views** — Ask for a table, chart, checklist, grouped list, or simulator in one sentence. Pin the ones you want to keep.
4. **Live controls** — Nudge any named number with **−** / **+**, or drag a slider, and every linked result updates.
5. **What-if scenarios** — Preview a change across the whole note, then **Apply** or **Discard** it.
6. **Linked notes** — Type `@` to reference another note and use its content in views.
7. **Runnable code blocks** — Run JavaScript in a sandbox, or Bash if you opt in. Nothing runs unless you click **Run**.
8. **Local-first and portable** — Data stays in SQLite on your machine, exports as Markdown, and syncs through encrypted files.

## Examples

### Plan a trip

Write a note like this:

```text
Nights: 5
Price: $120.00
```

Place the caret on a number's line and use **−** or **+** to adjust it, or **Edit** to enter a specific value. Ask Dendrite to create a view of the plan; linked controls can update the source number. **What if** previews changes without writing to the note. **Apply** writes the changes listed under **Will apply**; **Discard** drops them. **Result preview** shows how metrics respond without storing their calculated values.

## Writing on desktop

- In an empty note, choose **Try an interactive note** to open a separate recipe with a live calculation. No AI setup is required.
- Select text for **Bold**, **Link**, **Heading**, or **Checklist** actions. Markdown stays editable. Enter continues lists; Enter on an empty item exits the list. Click a checkbox to toggle it.
- Paste Markdown into a note to turn headings, quotes, and checklists into editable blocks.
- **Go to source** on a result or a view jumps to its source line when one is known.

### Turn a list into a view

Write a checklist or a set of expenses, then use **Ask Dendrite** to request a checklist, table, chart, or summary. Views are temporary by default; pin one if you want to keep it. Creating a view requires a configured AI provider.

## Download

Download an installer from [GitHub Releases](https://github.com/juliandavidmr/Dendrite/releases) when the next release is published:

- **macOS:** `.dmg` for Apple Silicon or Intel.
- **Windows:** `.exe` or `.msi`.
- **Linux:** `.deb` or `.AppImage`.

Installers are initially unsigned, so macOS Gatekeeper or Windows SmartScreen may show a warning. `SHA256SUMS.txt` is provided with release assets for checking downloads.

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

## For maintainers: releases & packaging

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

## How to use

1. Install Dendrite from a release and open it, or run it from the repository with Rust installed:

   ```sh
   cargo run --locked -p notes-desktop -- ./dendrite.sqlite3
   ```

2. Create a note and write in Markdown. Type `@` to link another note, or add named numbers to adjust them in place.
3. Configure an AI provider in **Settings**, then use **Ask Dendrite** to create a view. Pin a view to keep it; use **What if** to preview changes without modifying your note.
4. Export your notes as Markdown when you need a portable copy.

**Code execution:** Use **Run** next to a fenced `js`, `javascript`, `bash`, or `sh` block. If a block has no supported language, choose **JavaScript** or **Bash** in its header first. Editing, opening, and AI actions never run blocks. JavaScript uses a restricted interpreter. Bash is disabled by default and runs with your account permissions if you enable **Allow Desktop Bash Execution** in Settings.

**Sync between devices:** In Settings, enter the same randomly generated 32-byte key (64 hex digits) on each device. Export an encrypted sync bundle, transfer it and the key separately, then import and merge the bundle on the other device. Only import from trusted peers. Sync uses last-writer-wins at the note, pinned-view, and edge-list level; it does not merge text line by line. There is no account, relay, or automatic transfer. Bundles include sync history, including earlier versions and deletions, and are limited to 16 MiB.

## Supported AI providers

Configure a provider in **Settings**. Desktop CLI integrations require the corresponding CLI to be installed and authenticated; cloud providers require their own credentials, and Ollama must be enabled explicitly.

| Provider | Connection | Fast mode |
| --- | --- | --- |
| OpenAI | Cloud API | Priority tier for supported models |
| Anthropic | Cloud API | Fast mode for supported models |
| Gemini | Cloud API | Priority tier for supported models |
| OpenAI-compatible APIs, including xAI | Cloud API | Applied only to supported models on recognized OpenAI or xAI endpoints |
| Ollama | Local endpoint | Reduces or disables thinking for supported models |
| Codex | Desktop CLI | Fast tier for supported models |
| Claude | Desktop CLI | Fast mode for supported models |
| OpenCode | Desktop CLI | Managed through its model variants or configuration |
| Grok | Desktop CLI | Managed through its plan or configuration |
| AGY | Desktop CLI | Managed through model variant and reasoning effort |

**Fast mode is enabled by default** and can be disabled in Settings. Dendrite applies provider-specific speed settings only where it recognizes support; Settings shows whether they apply to the selected provider and model. Priority or fast service may incur different provider charges, and reduced thinking can affect response quality. Unsupported providers and models do not receive a Dendrite fast-mode setting.
