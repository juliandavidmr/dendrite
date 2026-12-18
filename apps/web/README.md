# Dendrite web core

`notes-web` is a pure Rust façade over `notes-domain`, `notes-eval`, and
`notes-graph`. It compiles to `wasm32-unknown-unknown` without OS or filesystem
access. It is not a browser editor and does not expose a JavaScript API yet.

From the workspace root:

```sh
rustup target add wasm32-unknown-unknown
cargo check --locked --target wasm32-unknown-unknown \
  -p notes-domain -p notes-eval -p notes-graph -p notes-ai -p notes-web
cargo test --locked -p notes-web
```

## Editor integration

- Give `DendriteWebEngine::upsert_note` host-assigned stable IDs and sync
  metadata. Use `lookup_titles` for the optional `@` picker. The host
  disambiguates results and passes the union of picked and compiled references
  to `set_dependencies`; the engine does not infer links from Markdown.
- An edit marks the note and its dependents dirty. Call `recompute` with a
  visible-note list and a batch limit, then refresh those IDs' annotations
  and active views. Dirty prerequisites come first. Run further batches on
  idle ticks. Inspect `cycle_diagnostics` for reference loops; a cycle does
  not stop the pass. Dirty notes do not expose stale annotation offsets.
- `suggestions` offers deterministic previews; call `evaluate_suggestion`
  explicitly to preview one (selection ranges are UTF-8 bytes). Use
  `evaluate_view` and `detect_drift` for accepted, whole-note View Specs.
  View evaluation reads current text and named arithmetic assignments for
  declared note IDs; it does not call AI or edit Markdown. Invalidate or
  regenerate a selection suggestion when its source text changes.
- `export_note_markdown` returns the original text byte-for-byte, without
  derived values or dependency metadata.

## Persistence and renderer boundaries

`serialize_snapshot` returns a versioned byte buffer of notes, sync metadata
(including tombstones), and resolved dependencies. The browser host is
responsible for committing the bytes atomically to OPFS or IndexedDB and
handling quota and I/O errors. Restore with `from_snapshot`, which returns
a new engine only on successful decoding. Derived caches and View Specs
are not stored in this snapshot. It is a handoff format, not a SQLite or
browser persistence implementation.

[Phase 0](../../docs/phase-0.md) found no exact crates.io package under either
`gpui_web` or `gpui-web`. Upstream web examples did not verify compatibility
with the pinned desktop GPUI releases. This target adds no renderer and
does not validate browser rendering, IME, or SQLite OPFS.
