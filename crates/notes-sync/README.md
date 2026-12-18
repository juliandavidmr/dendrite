# notes-sync

An in-memory, local-first operation log for notes, pinned views, and explicit note edges. It has no transport, persistence, or platform key store.

## Replica integration

- Keep a unique writer ID per replica. Stamp local operations with `replica.clock().tick(now_ms)` and commit them with `apply_local_op`. Before writing after a restart, restore the operation log and clock (or allocate a new writer ID); never reuse a writer timestamp for a different operation.
- Notes, pinned views, and each replacement edge list are separate last-writer-wins registers ordered by `(physical_ms, logical, replica)`. A delete is a stamped tombstone, not a missing entry; a later upsert revives it. Edge storage is independent of note visibility. Use an empty replacement to clear edges.
- Merge only authenticated, authorized peer data. A bundle may relay operations originally created by other replicas. Check `MergeSummary.error` before acknowledging a merge. A conflicting use of the same timestamp is invalid input, not a concurrent edit; concurrent writers have distinct replica IDs.
- Keep tombstones and losing operations in the log. Use `export_delta_since(None)` when delivery may have gaps. Only use an exclusive cutoff when the receiver is known to have all earlier operations; the greatest timestamp it has seen is not sufficient.

## Envelope version 1

The ciphertext encrypts the JSON operation array using [RFC 8439 ChaCha20-Poly1305](https://www.rfc-editor.org/rfc/rfc8439.html#section-2.8). The authenticated header is the 4-byte little-endian version followed by the UUID's 16 canonical bytes. The header and nonce are not confidential.

**Never reuse a 12-byte nonce with the same 32-byte key**, even across replicas or restarts. The host must manage unique nonce allocation across all devices sharing a key (for example, a distinct sender prefix with a durable counter), key distribution and rotation, peer authorization, and incoming size limits. Authentication by a shared key does not prove which peer sent a bundle or stop replay. The operation log handles idempotent replay; this crate does not provide an anti-replay transport or audited side-channel guarantees.
