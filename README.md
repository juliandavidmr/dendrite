<div align="center">

<img src="docs/icon.png" alt="Dendrite icon" width="128" height="128">

# Dendrite

**Notes that think with you.**

Dendrite reads what you write, understands the context, and acts on it: it does the math, answers your questions in place, and turns plain text into live tools. It runs on the AI you already use: Claude, Codex, AGY, OpenCode, and more.

[Download](#download) · [Examples](#examples) · [AI providers](#supported-ai-providers) · [Development](#development)

</div>

![Dendrite desktop app: a pizza recipe note with live calculations and an AI-built dough calculator](docs/screenshot.png)

<p align="center"><em>Write plain notes. Ask in one sentence. Get a live calculator wired back to your text.</em></p>

## Why Dendrite

- 🧠 **Proactive, not prompted.** Dendrite analyzes each note as you write and suggests what would help: a total, a breakdown, a chart, a simulator. Questions like *"How much flour do I need?"* get answered inline.
- 🎯 **Context-aware.** It reads numbers, units, percentages, and prose like *"3 items at $45 each with 15% off"*, and keeps every result in sync when the note changes.
- 🔌 **Your AI, your tools.** Plug in the CLI you already have installed and signed in (Claude, Codex, AGY, OpenCode, Grok) or use an API key for OpenAI, Anthropic, Gemini, or a local Ollama model. You don't need a new account.
- 🛠️ **Notes become tools.** One sentence turns a note into a table, chart, checklist, or simulator. Sliders write back to your text, so the note stays the single source of truth.
- 🔒 **Yours, on your machine.** Notes live in a local SQLite database, export to plain Markdown, and sync between devices only through encrypted bundles you move yourself.

## Features

| | Feature | What it does |
| --- | --- | --- |
| 💬 | **Inline answers** | Results appear next to the line that asks for them, whether it's a formula like `total / 2 =`, a list, or a question in plain words. |
| ✨ | **Proactive suggestions** | Dendrite proposes useful views for each note without being asked. |
| 📊 | **Interactive views** | Ask for a table, chart, checklist, grouped list, or simulator in one sentence. Pin the ones you want to keep. |
| 🎚️ | **Live controls** | Nudge any named number with **−** / **+**, or drag a slider, and every linked result updates. |
| 🔮 | **What-if scenarios** | Preview a change across the whole note, then **Apply** or **Discard** it. |
| 🔗 | **Linked notes** | Type `@` to reference another note and use its content in views. |
| ▶️ | **Runnable code blocks** | Run JavaScript in a sandbox, or Bash on desktop. Nothing runs unless you click **Run**. |
| 💾 | **Local-first and portable** | Data stays in SQLite on your machine, exports as Markdown, and syncs through encrypted files. |

## Examples

Paste any of these into a new note. Lines with `=` or `[ ]` are calculated locally; views and answers to questions in plain words need an [AI provider](#supported-ai-providers).

<details>
<summary><strong>🍽️ Split a dinner bill</strong></summary>

```markdown
# Friday dinner

people = 4
food = 186
drinks = 64
tip = 0.15
total = (food + drinks) * (1 + tip)
Each pays: total / people =
```

Dendrite shows the total and each share next to the lines. Change `people` with **−** / **+** and every result updates.

</details>

<details>
<summary><strong>💰 Monthly budget</strong></summary>

```markdown
# December budget

Income: $3,200

- Rent: $1,150
- Groceries: $420
- Transport: $90
- Subscriptions: $45
- Going out: $200

> [!question] How much can I save this month?
```

Dendrite answers the question inline. Ask for *"a pie chart of my expenses and a slider for groceries"* to get a view you can play with; **What if** shows what changes before you **Apply** it.

</details>

<details>
<summary><strong>🛒 Shopping with discounts</strong></summary>

```markdown
# New desk setup

Bought 2 monitors at $189 each with 10% discount and $15 shipping.

Total: [ ]
```

Dendrite reads the sentence, applies the discount and shipping, and fills in the total. It works in English and Spanish, with `$1,500` or `$1.500` number styles.

</details>

<details>
<summary><strong>✈️ Plan a trip</strong></summary>

```markdown
# Lisbon long weekend

Nights: 3
Hotel per night: $120
Flights: $240
Food per day: $45

- [ ] Book hotel
- [ ] Buy museum pass → @Lisbon ideas
```

Ask for *"a budget simulator with a slider for nights"*. The slider is linked to `Nights: 3`, so **Apply** writes the new value back into the note.

</details>

<details>
<summary><strong>🍕 Scale a recipe</strong></summary>

```markdown
# Neapolitan pizza night

Pizzas: 6
Dough ball: 250 g
Hydration: 65%
Salt: 3%

> [!question] How much flour, water and salt do I need?
```

Dendrite works out baker's percentages and answers inline (*Flour 891.8 g · Water 579.7 g…*). Ask for *"a dough calculator with a slider for pizzas"* to rescale the whole recipe at once.

</details>

<details>
<summary><strong>🏋️ Track training progress</strong></summary>

```markdown
# Squat program

| Week | Weight (kg) | Reps |
| --- | --- | --- |
| 1 | 60 | 5 |
| 2 | 65 | 5 |
| 3 | 70 | 5 |
| 4 | 72.5 | 5 |
```

Ask for *"a line chart of weight per week"* and pin it next to the table. The chart updates whenever you add a row.

</details>

<details>
<summary><strong>📚 Study plan</strong></summary>

```markdown
# Exam prep

topics = 42
done = 17
days = 20
Topics per day: (topics - done) / days =

- [x] Cardiology
- [x] Pulmonology
- [ ] Nephrology
- [ ] Endocrinology
```

Dendrite tells you how many topics you need per day. Ask for *"a checklist view grouped by done and pending"* to see your progress at a glance.

</details>

<details>
<summary><strong>💼 Freelance quote</strong></summary>

```markdown
# Website for Acme

hours = 38
rate = 65
subtotal = hours * rate
Total with 19% tax: subtotal * 1.19 =
```

Change `hours` or `rate` in place to update the quote. Use **What if** to compare a discounted rate before you send it.

</details>

## Download

Download an installer from [GitHub Releases](https://github.com/juliandavidmr/Dendrite/releases):

| Platform | Installers |
| --- | --- |
| macOS | `.dmg` for Apple Silicon or Intel |
| Windows | `.exe` or `.msi` |
| Linux | `.deb` or `.AppImage` |

> [!NOTE]
> Installers are not signed yet, so macOS Gatekeeper or Windows SmartScreen may show a warning. Each release includes `SHA256SUMS.txt` so you can verify your download.

## Getting started

1. Install Dendrite from a release and open it, or run it from the repository with Rust installed:

   ```sh
   cargo run --locked -p notes-desktop -- ./dendrite.sqlite3
   ```

2. Create a note and write in Markdown. Type `@` to link another note, or add named numbers to adjust them in place. In an empty note, choose **Try an interactive note** to see a live calculation without any AI setup.
3. Configure an AI provider in **Settings**, then use **Ask Dendrite** to create a view. Views are temporary until you pin them.
4. Export your notes as Markdown whenever you need a portable copy.

## Using Dendrite

<details>
<summary><strong>✍️ Writing</strong></summary>

- Select text for **Bold**, **Link**, **Heading**, or **Checklist** actions. Markdown stays editable.
- Enter continues lists; Enter on an empty item exits the list. Click a checkbox to toggle it.
- Paste Markdown into a note to turn headings, quotes, and checklists into editable blocks.
- **Go to source** on a result or a view jumps to its source line when one is known.

</details>

<details>
<summary><strong>🎚️ Live controls and what-if scenarios</strong></summary>

Place the caret on a number's line and use **−** or **+** to adjust it, or **Edit** to enter a specific value. Controls in a view can be linked to a number in the note.

- **What if** previews changes without writing to the note.
- **Apply** writes the changes listed under **Will apply**; **Discard** drops them.
- **Result preview** shows how metrics respond without storing their calculated values.

</details>

<details>
<summary><strong>▶️ Code blocks</strong></summary>

Use **Run** next to a fenced `js`, `javascript`, `bash`, or `sh` block. If a block has no supported language, choose **JavaScript** or **Bash** in its header first.

- Editing, opening, and AI actions never run blocks.
- JavaScript uses a restricted interpreter with no file, network, or process access.
- Bash is enabled by default on desktop and runs with your account permissions. Turn off **Allow Desktop Bash Execution** in Settings to disable it.

</details>

<details>
<summary><strong>🔄 Sync between devices</strong></summary>

1. In Settings, enter the same randomly generated 32-byte key (64 hex digits) on each device.
2. Export an encrypted sync bundle and transfer it and the key separately.
3. Import and merge the bundle on the other device. Only import from trusted peers.

Sync uses last-writer-wins at the note, pinned-view, and edge-list level; it does not merge text line by line. There is no account, relay, or automatic transfer. Bundles include sync history, including earlier versions and deletions, and are limited to 16 MiB.

</details>

<details>
<summary><strong>💾 Where your data lives</strong></summary>

Without a database path on the command line, Dendrite stores its SQLite database in the OS data directory and creates it automatically:

| Platform | Location |
| --- | --- |
| macOS | `~/Library/Application Support/Dendrite/dendrite.sqlite3` |
| Windows | `%APPDATA%\Dendrite\dendrite.sqlite3` |
| Linux | `$XDG_DATA_HOME/dendrite/dendrite.sqlite3` (or `~/.local/share/dendrite/dendrite.sqlite3`) |

Passing an explicit path (`notes-desktop ./dendrite.sqlite3`) overrides the default location.

</details>

## Supported AI providers

Configure a provider in **Settings**. Desktop CLI integrations require the corresponding CLI to be installed and signed in; cloud providers require their own credentials, and Ollama must be enabled explicitly.

| Provider | Connection | Fast mode |
| --- | --- | --- |
| Claude | Desktop CLI | Fast mode for supported models |
| Codex | Desktop CLI | Fast tier for supported models |
| AGY | Desktop CLI | Managed through model variant and reasoning effort |
| OpenCode | Desktop CLI | Managed through its model variants or configuration |
| Grok | Desktop CLI | Managed through its plan or configuration |
| Anthropic | Cloud API | Fast mode for supported models |
| OpenAI | Cloud API | Priority tier for supported models |
| Gemini | Cloud API | Priority tier for supported models |
| OpenAI-compatible APIs, including xAI | Cloud API | Applied only to supported models on recognized OpenAI or xAI endpoints |
| Ollama | Local endpoint | Reduces or disables thinking for supported models |

**Fast mode is enabled by default** and can be disabled in Settings. Dendrite applies provider-specific speed settings only where it recognizes support; Settings shows whether they apply to the selected provider and model. Priority or fast service may incur different provider charges, and reduced thinking can affect response quality.

## Development

### Architecture

The 100% Rust workspace has ten crates: seven layered libraries (domain, evaluation, graph, storage, AI, runner, and sync), the desktop and web apps, and `xtask`. The desktop app uses GPUI and `gpui-component`; the web crate exposes a WASM engine without the native UI or SQLite dependencies.

See [Product decisions](docs/discovery.md), [Stack comparison](docs/stack-comparison.md), and the [Glossary](GLOSSARY.md).

### Verification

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

### Releases and packaging

<details>
<summary>Release process for maintainers</summary>

Dendrite uses manual SemVer releases via `.github/workflows/release.yml`:

1. Bump `[workspace.package] version` in `Cargo.toml` (and run `cargo update --workspace` so `Cargo.lock` stays in sync), commit, and push to `master`.
2. Push a version tag (`git tag v0.1.0 && git push origin v0.1.0`) or create a GitHub Release with a `v*` tag. The workflow builds native installers across macOS (Apple Silicon and Intel `.dmg`), Windows (`.exe` NSIS and `.msi`), and Linux (`.deb` and `.AppImage`), attaches `SHA256SUMS.txt`, and publishes the release.
3. `workflow_dispatch` is also supported: pass an existing `tag` to rebuild and attach installers to that release, or leave `tag` empty for a packaging dry run without publishing.

Installers stay unsigned until code-signing certificates and notarization secrets are configured.

</details>
