use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use notes_domain::{Note, SyncMeta};
use notes_storage::{NoteStore, SyncSnapshot};
use notes_sync::{
    EncryptedSyncEnvelope, ReplicaId, SyncBundle, SyncOp, SyncReplica, decrypt_bundle,
    encrypt_bundle,
};
use uuid::Uuid;

use super::{Desktop, Result, preview_from_markdown};

const MAX_ENVELOPE_BYTES: usize = 16 * 1024 * 1024;

impl Desktop {
    pub fn export_sync(&mut self, path: &Path, key: &[u8; 32]) -> Result<()> {
        let bytes = self.store.sync_transaction(|current, log| -> Result<_> {
            let replica = capture_local(current, log)?;
            let bundle = replica.export_delta_since(None);
            let random = Uuid::new_v4().into_bytes();
            // Skip the UUID version and variant bytes to retain 96 random bits.
            let mut nonce = [0; 12];
            nonce[..6].copy_from_slice(&random[..6]);
            nonce[6..].copy_from_slice(&random[9..15]);
            let bytes = serde_json::to_vec(&encrypt_bundle(&bundle, key, nonce)?)?;
            if bytes.len() > MAX_ENVELOPE_BYTES {
                return Err("Encrypted sync bundle exceeds the 16 MiB file limit".into());
            }
            Ok((
                project(&bundle, current),
                serde_json::to_string(&bundle)?,
                bytes,
            ))
        })?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?
            .write_all(&bytes)?;
        Ok(())
    }

    pub fn import_sync(&mut self, path: &Path, key: &[u8; 32]) -> Result<usize> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take((MAX_ENVELOPE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_ENVELOPE_BYTES {
            return Err("Encrypted sync bundle exceeds the 16 MiB file limit".into());
        }
        let envelope: EncryptedSyncEnvelope = serde_json::from_slice(&bytes)?;
        let incoming = decrypt_bundle(&envelope, key)?;
        let active = self.note.as_ref().map(|note| note.id);
        let count = self.store.sync_transaction(|current, log| -> Result<_> {
            let mut replica = capture_local(current, log)?;
            let merged = replica.merge_bundle(&incoming);
            if let Some(error) = merged.error {
                return Err(error.into());
            }
            let bundle = replica.export_delta_since(None);
            Ok((
                project(&bundle, current),
                serde_json::to_string(&bundle)?,
                merged.new_ops,
            ))
        })?;
        let stored_notes = self.store.list_notes()?;
        self.previews.clear();
        self.headers = stored_notes
            .into_iter()
            .map(|note| {
                self.previews
                    .insert(note.id, preview_from_markdown(&note.markdown));
                (note.id, note.title, note.sync.modified_at_ms)
            })
            .collect();
        // Opening normally dismisses the outgoing view, which would rewrite synced edges.
        self.note = None;
        self.view = None;
        self.pinned.clear();
        self.filters.clear();
        self.load_edges()?;
        if let Some(id) = active
            .filter(|id| self.headers.iter().any(|row| row.0 == *id))
            .or_else(|| self.headers.first().map(|row| row.0))
        {
            self.open(id)?;
        }
        Ok(count)
    }
}

fn same_content(left: &Note, right: &Note) -> bool {
    left.sync.deleted == right.sync.deleted
        && (left.sync.deleted || (left.title == right.title && left.markdown == right.markdown))
}

fn capture_local(current: &SyncSnapshot, log: Option<&str>) -> Result<SyncReplica> {
    let mut replica = SyncReplica::new(ReplicaId(Uuid::new_v4()));
    let baseline = if let Some(log) = log {
        let bundle: SyncBundle = serde_json::from_str(log)?;
        if let Some(error) = replica.merge_bundle(&bundle).error {
            return Err(error.into());
        }
        project(&bundle, current)
    } else {
        SyncSnapshot::default()
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    for note in current.notes.values() {
        if baseline
            .notes
            .get(&note.id)
            .is_some_and(|old| same_content(old, note))
        {
            continue;
        }
        let ts = replica.clock().tick(now)?;
        let op = if note.sync.deleted {
            SyncOp::DeleteNote {
                note_id: note.id,
                ts,
            }
        } else {
            SyncOp::UpsertNote {
                note: note.clone(),
                ts,
            }
        };
        replica.apply_local_op(op)?;
    }
    for spec in current
        .views
        .values()
        .filter(|spec| baseline.views.get(&spec.id) != Some(*spec))
    {
        let ts = replica.clock().tick(now)?;
        replica.apply_local_op(SyncOp::UpsertPinnedView {
            spec: spec.clone(),
            ts,
        })?;
    }
    for &view_id in baseline
        .views
        .keys()
        .filter(|id| !current.views.contains_key(id))
    {
        let ts = replica.clock().tick(now)?;
        replica.apply_local_op(SyncOp::DeletePinnedView { view_id, ts })?;
    }
    for &dependent in current.edges.keys().chain(
        baseline
            .edges
            .keys()
            .filter(|id| !current.edges.contains_key(id)),
    ) {
        if current.edges.get(&dependent) == baseline.edges.get(&dependent) {
            continue;
        }
        let ts = replica.clock().tick(now)?;
        let dependencies = current.edges.get(&dependent).cloned().unwrap_or_default();
        replica.apply_local_op(SyncOp::ReplaceEdges {
            dependent,
            dependencies,
            ts,
        })?;
    }
    Ok(replica)
}

/// The replica exports in HLC order, so the last operation for each entity wins.
fn project(bundle: &SyncBundle, current: &SyncSnapshot) -> SyncSnapshot {
    let mut next = SyncSnapshot::default();
    for op in &bundle.ops {
        match op {
            SyncOp::UpsertNote { note, .. } => {
                next.notes.insert(note.id, note.clone());
            }
            SyncOp::DeleteNote { note_id, ts } => {
                let mut note = current.notes.get(note_id).cloned().unwrap_or_else(|| Note {
                    id: *note_id,
                    title: String::new(),
                    markdown: String::new(),
                    sync: SyncMeta {
                        revision: 0,
                        created_at_ms: ts.physical_ms,
                        modified_at_ms: ts.physical_ms,
                        deleted: true,
                    },
                });
                note.sync.deleted = true;
                note.sync.modified_at_ms = note.sync.modified_at_ms.max(ts.physical_ms);
                next.notes.insert(*note_id, note);
            }
            SyncOp::UpsertPinnedView { spec, .. } => {
                next.views.insert(spec.id, spec.clone());
            }
            SyncOp::DeletePinnedView { view_id, .. } => {
                next.views.remove(view_id);
            }
            SyncOp::ReplaceEdges {
                dependent,
                dependencies,
                ..
            } => {
                next.edges.insert(*dependent, dependencies.clone());
            }
        }
    }
    for note in next.notes.values_mut() {
        if let Some(old) = current
            .notes
            .get(&note.id)
            .filter(|old| same_content(old, note))
        {
            *note = old.clone();
        }
    }
    // Keep unresolved entities in the log until their foreign keys arrive.
    next.views
        .retain(|_, spec| next.notes.contains_key(&spec.source_note));
    next.edges.retain(|dependent, dependencies| {
        dependencies.retain(|id| next.notes.contains_key(id));
        dependencies.sort_by_key(|id| id.0);
        dependencies.dedup();
        next.notes.contains_key(dependent) && !dependencies.is_empty()
    });
    next
}
