# Product discovery

## D1 — Product identity · Confirmed

Keep the experience of a notes app. People can build personal tools through writing without starting a separate app-building workflow. Support both proactive assistance and deliberate operations on selected text.

## D2 — General-purpose assistance · Confirmed

Help organize information across content types. Turn text into interactive tools only when the user wants that behavior. What signals intent remains open.

## D3 — Immutable text and derived views · Confirmed

The Note's original text is the immutable source of truth by default. Proactive assistance, computations, and ephemeral interfaces render as reactive Derived Views over the text. In-place mutation of the Note's text happens only on explicit user action (e.g., applying a result back to the text).

## D4 — Two-tier proactivity · Confirmed

Proactivity is split into two tiers:
1. Deterministic, unambiguous computations (e.g., clear arithmetic expressions) may appear automatically as subtle Inline Annotations without shifting or mutating text.
2. Any AI-driven behavior or Derived View (grouping, ordering, ephemeral UI) never auto-opens; it surfaces only as a non-intrusive Suggestion (or on text selection) and materializes only when the user accepts it.

## D5 — AI as deterministic compiler with drift recompilation · Confirmed

Once accepted, a Derived View runs locally via a deterministic View Spec (compile-once, run-locally on every keystroke) for instant latency, offline resilience, and predictable cost. When edits drastically change the Note's structure or break the current View Spec's assumptions (structural drift), the system performs a debounced background AI re-compilation/re-evaluation to adapt the view without blocking typing.

## D6 — Declarative UI primitives · Confirmed

Ephemeral interfaces are composed from a bounded, composable catalog of declarative UI primitives (grouped lists, tables, metrics, checklists, simple charts, filters, sliders, buttons, selects, checkboxes, radio buttons, and basic inputs) wired to a safe expression DSL. Arbitrary AI-generated HTML/JS/CSS UI code is explicitly out of scope for now.

## D7 — Executable code blocks (Phase 2, manual-only) · Confirmed

Executable code blocks (JS, Bash) are deferred to Phase 2 (out of MVP). When introduced, they follow strict safety and platform boundaries:
1. Manual execution only (explicit user trigger; never auto-run, never reactive, never AI-triggered).
2. Sandboxed JS runs on both Desktop and Web; Bash runs on Desktop only (explicit opt-in).

## D8 — Local SQLite storage and ephemeral-by-default views · Confirmed

All Notes, full-text indices, caches, and pinned View Specs are stored in a local SQLite database (native on Desktop, WASM/OPFS on Web), with clean Markdown (`.md`) export so user prose remains portable without proprietary syntax. Derived Views are ephemeral by default and vanish when closed; they persist only when explicitly pinned by the user.

## D9 — Cross-note reactive dependency graph from day 1 · Confirmed

The reactive Dependency Graph spans both intra-note and cross-note references from day 1, supporting cascading updates with cycle detection (preventing infinite loops/self-reference breakage) and safe propagation. To preserve editor speed and low resource usage across thousands of notes, downstream invalidation must stay off the typing critical path (dirty-flag marking + lazy/background recomputation for non-visible notes).

## D10 — Pluggable AI providers, CLI adapters, and per-task routing · Confirmed

No local LLM runtime is embedded in the app binary. AI runs through a pluggable provider adapter supporting:
- Cloud APIs (BYOK: OpenAI, Anthropic, Gemini, etc.).
- Local endpoints (Ollama, LM Studio, etc.) strictly opt-in when configured by the user.
- Installed local CLI tools (`claude`, `codex`, `grok`, `opencode`, etc.) on Desktop (asymmetric: unavailable in Web browsers).
- Operation-group model routing, allowing different models to be assigned per task category (e.g., fast/cheap models for Suggestions vs. stronger models for compiling complex View Specs).

## D11 — 100% Rust native stack (`GPUI` + `gpui-component`) & performance budgets · Confirmed

Single-language, pure-Rust architecture organized as a strict layered Cargo workspace (`crates/*`, `apps/*`):
- **Core engine (`crates/*`):** Incremental parser, expression DSL, cross-note Dependency Graph, View Spec compiler/runtime, SQLite persistence (native `rusqlite` on Desktop; SQLite WASM/OPFS on Web), and pluggable AI/CLI provider adapters.
- **UI layer:** `GPUI` (`zed-industries/gpui`, Apache-2.0) + `gpui-component` for native GPU-accelerated Desktop (macOS/Windows/Linux) and Web (`gpui_web` via WebGPU/WebGL2 `<canvas>`), eliminating JS/TS layers, WebView RAM overhead, and IPC bridges.
- **Accepted trade-off:** Web `<canvas>` prioritizes desktop browsers over mobile virtual keyboards and web screen-reader accessibility.
- **Pre-MVP gate:** Validate a focused spike covering Inline Annotations in `GPUI` + `gpui-component`, `gpui_web` + SQLite OPFS, and the quantifiable performance budgets in [docs/stack-comparison.md](./stack-comparison.md) before full feature build-out.

## D12 — Hybrid cross-note references · Confirmed

Cross-note edges in the Dependency Graph support two complementary paths without requiring mandatory syntax:
1. **Natural language + compiled note IDs:** When the user refers to other notes in plain prose, AI resolves candidate notes via local SQLite/FTS5 (prompting quick disambiguation only on ambiguity) and compiles explicit stable note IDs into the View Spec—leaving the Note's original text untouched.
2. **Optional `@` quick picker:** For deterministic, zero-AI precision, typing `@` opens an optional note-reference picker.

## D13 — Two-level View Spec control & inspectability · Confirmed

User control over generated Derived Views follows progressive disclosure:
1. **Default (non-technical):** Natural-language refinement directly on the active view (recompiles the View Spec) plus quick actions (Pin, Recompile, Dismiss, Apply back to text).
2. **Advanced opt-in (hidden by default):** An optional "Inspect View Spec" panel allowing users to audit or manually edit the underlying declarative View Spec and expression DSL.

## D14 — Local-only MVP with sync-ready SQLite schema · Confirmed

MVP is strictly local-only (no accounts, cloud relay, or multi-device sync), supporting clean `.md` import/export and local SQLite backup/export. From day 1, the SQLite schema uses stable UUIDs and logical timestamps/versions so end-to-end encrypted / CRDT sync can be added in Phase 2 without a data-model rewrite.

## D15 — Phased delivery: Phase 0 spike + Desktop-first MVP v0.1 (`wasm32` CI guardrail) · Confirmed

Execution follows a gated two-stage rollout:
1. **Phase 0 (Technical Spike Gate):** Layered Rust Cargo workspace (`crates/*`, `apps/*`), `GPUI` + `gpui-component` editor with Inline Annotations, `gpui_web` + SQLite OPFS validation, and a 5,000-note Dependency Graph benchmark against the budgets in [docs/stack-comparison.md](./stack-comparison.md).
2. **Phase 1 (MVP v0.1 — Desktop-first):** Local SQLite + FTS5 + `.md` export, deterministic Inline Annotations, cross-note Dependency Graph with cycle detection and hybrid references, two-tier proactivity, declarative View Specs (Pin, natural-language refinement, opt-in inspector), and pluggable AI adapters (BYOK, opt-in Ollama, Desktop CLIs, per-task routing). All core `crates/*` compile to `wasm32` in CI from day 1; `apps/web` (`gpui_web`) ships as the immediate follow-up milestone once the Desktop v0.1 flow is validated.
3. **Phase 2 (Deferred):** Manual-only executable code blocks (JS sandboxed / Desktop-only Bash) and multi-device E2E/CRDT sync.

## Evidence and open questions

In Obsidian, the founder wanted to order PRs by stack position and separately group them by topic. Because one plain-text block cannot hold two orderings at once, Derived Views let multiple reactive perspectives coexist without risking destructive edits.

Hypothesis: a selection can identify the relevant input without requiring the user to specify an operation. Selection alone does not establish intent to change the text.

Open:
- None — product discovery & architecture Grill Me complete (D1–D15 confirmed). Ready for Phase 0 spike planning and workspace scaffolding.
