# Phase 0 — Technical Spike & Layered Rust Workspace
Branch: `master` (explicitly requested current branch). Delivery: local commit only. Runner: Cargo.

## Specs
- S1: “Scaffold the strict layered 100% Rust Cargo workspace and prove the Phase 0 technical spike gates”.
- S2: “All workspace crates compile cleanly: `cargo check --workspace` and `cargo test --workspace` pass.”
- S3: “`cargo xtask layers` passes.”
- S4: “`cargo check --target wasm32-unknown-unknown -p notes-domain -p notes-eval -p notes-graph -p notes-web` (or the exact web package name) passes.”
- S5: “Release benchmark output for the 5,000-note / 50,000-edge cross-note dirty invalidation pass.”
- S6: “Commit your work on the current branch using a conventional commit message (no `Co-Authored-By`).”
- S7: “Report exact crate versions used, command outputs, benchmark numbers, and any gotchas discovered for `gpui` / `gpui-component` / `gpui_web`.”

## Tasks
- [x] T1 (S1–S5, inline): Build the workspace and run the spike gates.
- [x] T2 (S6–S7, inline): Record evidence in the same commit as the spike on the current branch.

## Log
- L1: Orca task `task_3c185786cf15`, dispatch `ctx_785a15f7b4cf`. Scope: domain, deterministic arithmetic, Dependency Graph, native SQLite/FTS5, AI config and mock, GPUI editor, WASM core entry point, layer checker, and CI.
- L2: Observed RED integration compilation before adding the public interfaces, then GREEN (four integration tests). Native check, WASM check, layer checker (including negative probe), and release graph benchmark passed. See docs/phase-0.md for evidence and limitations.
