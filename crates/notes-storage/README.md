# Notes storage

The native SQLite store upgrades Phase 0 databases in one transaction. It preserves note UUIDs, source text, revisions, modification times, and pinned View Specs. Phase 0 had no creation timestamp, so migration uses the stored modification time. If duplicate legacy rows share a View Spec UUID, the newest row wins.

`create_note` assigns a UUID and initial revision. `upsert_note` stores a new note at revision 1 or updates a live note only when its input revision matches the stored revision. Use the returned Note for the next edit. `get_note` can read tombstones; search, the picker, and Markdown export exclude them. Settings and database backups are local and unencrypted; prefer environment-variable references over storing API keys.

Search uses literal terms, double-quoted phrases, and a trailing `*` for prefix matching. Other punctuation is not interpreted as FTS syntax. The picker prioritizes title prefixes and falls back to FTS matches; an empty picker shows recent notes.

Markdown export writes the original UTF-8 source without metadata. Import uses the filename stem as the title. Bulk export allocates unique sanitized names and does not replace old files. The no-overwrite exports and SQLite backup publish atomically using hard links, requiring a destination filesystem that supports them.

Run `cargo run --release -p notes-storage --example fts5_search` for the deterministic 5,000-note benchmark. It times 25 prefix and 25 phrase searches (limit 20) and exits nonzero if p95 is not below 15 ms.
