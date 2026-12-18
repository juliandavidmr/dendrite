//! Local operation log and authenticated bundle format. See the crate README for host obligations.
#![forbid(unsafe_code)]

use std::{collections::BTreeMap, ops::Bound};

use notes_domain::{Note, NoteId, ViewSpec, ViewSpecId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const SYNC_FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReplicaId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct HlcTimestamp {
    pub physical_ms: i64,
    pub logical: u32,
    pub replica: ReplicaId,
}

impl HlcTimestamp {
    pub fn tick(self, now_ms: i64) -> Result<Self, SyncError> {
        self.observe(self, now_ms)
    }

    pub fn observe(self, remote: Self, now_ms: i64) -> Result<Self, SyncError> {
        let latest = self.max(remote);
        let (physical_ms, logical) = if now_ms > latest.physical_ms {
            (now_ms, 0)
        } else if let Some(next) = latest.logical.checked_add(1) {
            (latest.physical_ms, next)
        } else {
            (
                latest
                    .physical_ms
                    .checked_add(1)
                    .ok_or(SyncError::ClockExhausted)?,
                0,
            )
        };
        Ok(Self {
            physical_ms,
            logical,
            replica: self.replica,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SyncOp {
    UpsertNote {
        note: Note,
        ts: HlcTimestamp,
    },
    DeleteNote {
        note_id: NoteId,
        ts: HlcTimestamp,
    },
    UpsertPinnedView {
        spec: ViewSpec,
        ts: HlcTimestamp,
    },
    DeletePinnedView {
        view_id: ViewSpecId,
        ts: HlcTimestamp,
    },
    ReplaceEdges {
        dependent: NoteId,
        dependencies: Vec<NoteId>,
        ts: HlcTimestamp,
    },
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Entity {
    Note(Uuid),
    View(Uuid),
    Edges(Uuid),
}

impl SyncOp {
    pub fn timestamp(&self) -> HlcTimestamp {
        match self {
            Self::UpsertNote { ts, .. }
            | Self::DeleteNote { ts, .. }
            | Self::UpsertPinnedView { ts, .. }
            | Self::DeletePinnedView { ts, .. }
            | Self::ReplaceEdges { ts, .. } => *ts,
        }
    }

    fn entity(&self) -> Entity {
        match self {
            Self::UpsertNote { note, .. } => Entity::Note(note.id.0),
            Self::DeleteNote { note_id, .. } => Entity::Note(note_id.0),
            Self::UpsertPinnedView { spec, .. } => Entity::View(spec.id.0),
            Self::DeletePinnedView { view_id, .. } => Entity::View(view_id.0),
            Self::ReplaceEdges { dependent, .. } => Entity::Edges(dependent.0),
        }
    }

    fn validate(&self) -> Result<(), SyncError> {
        if let Self::UpsertPinnedView { spec, .. } = self {
            if !spec.pinned {
                return Err(SyncError::UnpinnedView);
            }
            // JSON turns nonfinite floats into null, which the ViewSpec schema cannot read.
            let _: ViewSpec = serde_json::from_value(serde_json::to_value(spec)?)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncBundle {
    pub format_version: u32,
    pub source_replica: ReplicaId,
    pub ops: Vec<SyncOp>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SyncError {
    AuthenticationFailed,
    ClockExhausted,
    InvalidLocalTimestamp,
    ConflictingTimestamp(HlcTimestamp),
    UnsupportedVersion(u32),
    UnpinnedView,
    MessageTooLarge,
    Codec,
}

impl From<serde_json::Error> for SyncError {
    fn from(_: serde_json::Error) -> Self {
        Self::Codec
    }
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AuthenticationFailed => f.write_str("sync envelope authentication failed"),
            Self::ClockExhausted => f.write_str("hybrid logical clock exhausted"),
            Self::InvalidLocalTimestamp => {
                f.write_str("local timestamp must advance the replica clock")
            }
            Self::ConflictingTimestamp(ts) => write!(f, "conflicting operations at {ts:?}"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported sync version {version}"),
            Self::UnpinnedView => f.write_str("only pinned views can be synced"),
            Self::MessageTooLarge => f.write_str("sync message exceeds the ChaCha20 counter limit"),
            Self::Codec => f.write_str("invalid sync JSON payload"),
        }
    }
}

impl std::error::Error for SyncError {}

fn check_version(version: u32) -> Result<(), SyncError> {
    if version == SYNC_FORMAT_VERSION {
        Ok(())
    } else {
        Err(SyncError::UnsupportedVersion(version))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MergeSummary {
    pub new_ops: usize,
    pub notes_changed: usize,
    pub views_changed: usize,
    pub edges_changed: usize,
    /// A rejected bundle never modifies the clock, log, or winners.
    pub error: Option<SyncError>,
}

pub struct SyncReplica {
    clock: HlcTimestamp,
    log: BTreeMap<HlcTimestamp, SyncOp>,
    winners: BTreeMap<Entity, HlcTimestamp>,
}

impl SyncReplica {
    pub fn new(replica: ReplicaId) -> Self {
        Self {
            clock: HlcTimestamp {
                physical_ms: i64::MIN,
                logical: 0,
                replica,
            },
            log: BTreeMap::new(),
            winners: BTreeMap::new(),
        }
    }

    /// Use tick(now_ms) to stamp a local operation before applying it.
    pub fn clock(&self) -> HlcTimestamp {
        self.clock
    }

    pub fn apply_local_op(&mut self, op: SyncOp) -> Result<bool, SyncError> {
        let ts = op.timestamp();
        if ts.replica != self.clock.replica || ts <= self.clock {
            return Err(SyncError::InvalidLocalTimestamp);
        }
        op.validate()?;
        Ok(self.record(op).is_some())
    }

    /// Exclusive cutoff, valid only if the recipient already has every operation at or
    /// below it. A maximum observed HLC alone is not proof of complete delivery.
    pub fn export_delta_since(&self, since: Option<HlcTimestamp>) -> SyncBundle {
        let lower = since.map_or(Bound::Unbounded, Bound::Excluded);
        SyncBundle {
            format_version: SYNC_FORMAT_VERSION,
            source_replica: self.clock.replica,
            ops: self
                .log
                .range((lower, Bound::Unbounded))
                .map(|(_, op)| op.clone())
                .collect(),
        }
    }

    pub fn merge_bundle(&mut self, bundle: &SyncBundle) -> MergeSummary {
        self.try_merge(bundle).unwrap_or_else(|error| MergeSummary {
            error: Some(error),
            ..MergeSummary::default()
        })
    }

    fn try_merge(&mut self, bundle: &SyncBundle) -> Result<MergeSummary, SyncError> {
        check_version(bundle.format_version)?;
        let mut fresh = BTreeMap::new();
        for op in &bundle.ops {
            let ts = op.timestamp();
            if let Some(existing) = self.log.get(&ts).or_else(|| fresh.get(&ts).copied()) {
                if existing != op {
                    return Err(SyncError::ConflictingTimestamp(ts));
                }
            } else {
                op.validate()?;
                fresh.insert(ts, op);
            }
        }

        let mut summary = MergeSummary {
            new_ops: fresh.len(),
            ..MergeSummary::default()
        };
        // Newest first so each changed register is counted at most once per bundle.
        for op in fresh.into_values().rev() {
            match self.record(op.clone()) {
                Some(Entity::Note(_)) => summary.notes_changed += 1,
                Some(Entity::View(_)) => summary.views_changed += 1,
                Some(Entity::Edges(_)) => summary.edges_changed += 1,
                None => {}
            }
        }
        Ok(summary)
    }

    fn record(&mut self, op: SyncOp) -> Option<Entity> {
        let ts = op.timestamp();
        let entity = op.entity();
        // Store the maximum observed clock pair; the next local tick increments it.
        let latest = self.clock.max(ts);
        self.clock.physical_ms = latest.physical_ms;
        self.clock.logical = latest.logical;
        self.log.insert(ts, op);
        if self
            .winners
            .get(&entity)
            .is_none_or(|current| *current < ts)
        {
            self.winners.insert(entity, ts);
            Some(entity)
        } else {
            None
        }
    }

    fn winner(&self, entity: Entity) -> Option<(HlcTimestamp, &SyncOp)> {
        let ts = *self.winners.get(&entity)?;
        Some((ts, &self.log[&ts]))
    }

    /// Outer None means unknown; an entry containing None is a tombstone.
    pub fn note_entry(&self, id: NoteId) -> Option<(HlcTimestamp, Option<&Note>)> {
        let (ts, op) = self.winner(Entity::Note(id.0))?;
        let note = match op {
            SyncOp::UpsertNote { note, .. } if !note.sync.deleted => Some(note),
            _ => None,
        };
        Some((ts, note))
    }

    /// Outer None means unknown; an entry containing None is a tombstone.
    pub fn view_entry(&self, id: ViewSpecId) -> Option<(HlcTimestamp, Option<&ViewSpec>)> {
        let (ts, op) = self.winner(Entity::View(id.0))?;
        let spec = match op {
            SyncOp::UpsertPinnedView { spec, .. } => Some(spec),
            _ => None,
        };
        Some((ts, spec))
    }

    /// Empty dependencies clear an edge set and retain its winning timestamp.
    pub fn edges_entry(&self, id: NoteId) -> Option<(HlcTimestamp, &[NoteId])> {
        let (ts, op) = self.winner(Entity::Edges(id.0))?;
        match op {
            SyncOp::ReplaceEdges { dependencies, .. } => Some((ts, dependencies)),
            _ => unreachable!("edge register must contain an edge operation"),
        }
    }
}

mod aead;
pub use aead::{EncryptedSyncEnvelope, decrypt_bundle, encrypt_bundle};
