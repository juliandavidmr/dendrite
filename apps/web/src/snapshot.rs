use std::fmt;

use notes_domain::SyncMeta;

use super::{DendriteWebEngine, Note, NoteId};

const HEADER: &[u8] = b"DENDRITE-WEB\x01";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SnapshotError;

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invalid or unsupported Dendrite web snapshot")
    }
}

impl std::error::Error for SnapshotError {}

impl DendriteWebEngine {
    /// Encode notes (including tombstones) and stable links, not derived caches.
    pub fn serialize_snapshot(&self) -> Vec<u8> {
        let mut bytes = HEADER.to_vec();
        write_len(&mut bytes, self.notes.len());
        for entry in self.notes.values() {
            let note = &entry.note;
            bytes.extend(note.id.0.as_u128().to_le_bytes());
            bytes.extend(note.sync.revision.to_le_bytes());
            bytes.extend(note.sync.created_at_ms.to_le_bytes());
            bytes.extend(note.sync.modified_at_ms.to_le_bytes());
            bytes.push(u8::from(note.sync.deleted));
            for text in [&note.title, &note.markdown] {
                write_len(&mut bytes, text.len());
                bytes.extend(text.as_bytes());
            }
            write_len(&mut bytes, entry.dependencies.len());
            for id in &entry.dependencies {
                bytes.extend(id.0.as_u128().to_le_bytes());
            }
        }
        bytes
    }

    /// Decode into a new engine; invalid bytes cannot partially replace a live engine.
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self, SnapshotError> {
        let mut input = Reader(bytes.strip_prefix(HEADER).ok_or(SnapshotError)?);
        let mut engine = Self::default();
        for _ in 0..input.len()? {
            let id = input.id()?;
            if engine.notes.contains_key(&id.0.as_u128()) {
                return Err(SnapshotError);
            }
            let sync = SyncMeta {
                revision: i64::from_le_bytes(input.array()?),
                created_at_ms: i64::from_le_bytes(input.array()?),
                modified_at_ms: i64::from_le_bytes(input.array()?),
                deleted: match input.array()? {
                    [0] => false,
                    [1] => true,
                    _ => return Err(SnapshotError),
                },
            };
            let title = input.string()?;
            let markdown = input.string()?;
            let count = input.len()?;
            let dependencies = input
                .take(count.checked_mul(16).ok_or(SnapshotError)?)?
                .chunks_exact(16)
                .map(|bytes| {
                    NoteId::from_u128(u128::from_le_bytes(
                        bytes.try_into().expect("16-byte chunk"),
                    ))
                })
                .collect();
            engine.upsert_note(Note {
                id,
                title,
                markdown,
                document: None,
                folder_id: None,
                parent_note_id: None,
                sync,
            });
            engine
                .notes
                .get_mut(&id.0.as_u128())
                .expect("inserted note")
                .dependencies = dependencies;
        }
        if !input.0.is_empty() {
            return Err(SnapshotError);
        }
        // All notes are already dirty. Reconnect only after inserting them to
        // avoid walking the same downstream chain for every restored note.
        for entry in engine.notes.values_mut() {
            entry.dependencies.sort_unstable_by_key(|id| id.0);
            entry.dependencies.dedup();
            if !entry.note.sync.deleted {
                engine
                    .graph
                    .replace_dependencies(entry.note.id, entry.dependencies.iter().copied());
            }
        }
        Ok(engine)
    }
}

fn write_len(output: &mut Vec<u8>, len: usize) {
    output.extend((len as u64).to_le_bytes());
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], SnapshotError> {
        let (read, rest) = self.0.split_at_checked(count).ok_or(SnapshotError)?;
        self.0 = rest;
        Ok(read)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], SnapshotError> {
        self.take(N)?.try_into().map_err(|_| SnapshotError)
    }

    fn len(&mut self) -> Result<usize, SnapshotError> {
        u64::from_le_bytes(self.array()?)
            .try_into()
            .map_err(|_| SnapshotError)
    }

    fn id(&mut self) -> Result<NoteId, SnapshotError> {
        Ok(NoteId::from_u128(u128::from_le_bytes(self.array()?)))
    }

    fn string(&mut self) -> Result<String, SnapshotError> {
        let len = self.len()?;
        Ok(std::str::from_utf8(self.take(len)?)
            .map_err(|_| SnapshotError)?
            .to_owned())
    }
}
