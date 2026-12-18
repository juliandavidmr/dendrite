# Phase 0 spike

The desktop spike uses native GPUI and bundled SQLite. The web spike checks the deterministic Rust core on WASM; it does not yet ship a browser editor or prove OPFS persistence.

## Run on macOS

Use Rust 1.96.0 and a full Xcode installation. If Metal shader compilation reports a missing toolchain, run `xcodebuild -downloadComponent MetalToolchain` and retry.

```sh
cargo run --locked -p notes-desktop -- ./notes.sqlite3
```

Try `2 + 3 * 4 =`. The annotation pane shows `14` without adding the result to the editor. Edit the formula to see the annotation update. Use **Save note** to store the Markdown and reopen the same database to load it.

To export saved Markdown (the output must not already exist):

```sh
cargo run --locked -p notes-desktop -- ./notes.sqlite3 --export ./note.md
```

The spike uses one editable Note per opened database. Annotations use byte ranges and appear in a separate pane, not as editor decorations. The evaluator accepts standalone arithmetic lines ending in `=`, supporting decimal numbers, negative operands, parentheses, and the four basic operations. AI routing is configuration plus a stub; no network or CLI is invoked.

## Verification

```sh
cargo check --locked --workspace
cargo test --locked --workspace
cargo xtask layers
rustup target add wasm32-unknown-unknown
cargo check --locked --target wasm32-unknown-unknown \
  -p notes-domain -p notes-eval -p notes-graph -p notes-web
cargo run --locked --release -p notes-graph --example dirty_invalidation
```

Local results: workspace check passed, all four integration tests passed, and the WASM check passed. The layer checker printed `Layer boundaries valid (8 packages)` and rejected an injected eval-to-graph link. The desktop window displayed the initial result separately from the source text; native UI input could not be driven with the available automation. A CLI probe exported a saved fixture byte-for-byte and refused to overwrite it.

On an Apple M1 Pro (aarch64-apple-darwin, macOS 27.2.1, Rust 1.96.0), the release benchmark printed:

```text
5,000 notes / 50,000 edges / depth 10 / 500 marked / 100 samples
min=103292 ns, p50=112625 ns, p95=134750 ns, max=179000 ns
```

Graph creation is outside the timer. Every run checks that all 500 expected Notes (root included) are marked; the benchmark fails if any run reaches 10 ms. This measures invalidation, not recomputation or typing latency.

## Dependency evidence

- [`gpui 0.2.2`](https://crates.io/crates/gpui/0.2.2) and [`gpui-component 0.5.1`](https://crates.io/crates/gpui-component/0.5.1) build together without Git patches. The GPUI dependency tree emits a Rust future-incompatibility warning for `block 0.1.6`.
- [`rusqlite 0.38.0`](https://crates.io/crates/rusqlite/0.38.0) uses bundled SQLite. Integration tests exercise FTS5 indexing and Markdown export data independently of pinned View Specs.
- [`uuid 1.23.0`](https://crates.io/crates/uuid/1.23.0) is shared by the core. Only the desktop crate enables random v4 generation.
- The lockfile also pins `serde 1.0.230`, `serde_json 1.0.157`, and `libsqlite3-sys 0.36.0`.
- Neither `cargo info gpui_web` nor `cargo info gpui-web` found an exact crates.io package. [Upstream GPUI web examples](https://github.com/zed-industries/zed/blob/main/crates/gpui/examples/README.md) do not establish compatibility with the pinned desktop releases. No unofficial web package was substituted. Browser GPU rendering, SQLite OPFS, IME, and the remaining latency/footprint budgets are unverified.
