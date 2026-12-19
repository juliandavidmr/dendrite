use notes_domain::{LayoutDirection, Note, NoteId, SyncMeta, ViewPrimitive, ViewSpec, ViewSpecId};
use notes_sync::*;
use uuid::Uuid;

fn id(n: u128) -> ReplicaId {
    ReplicaId(Uuid::from_u128(n))
}

fn note(title: &str) -> Note {
    Note {
        id: NoteId::from_u128(1),
        title: title.into(),
        markdown: String::new(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            modified_at_ms: 0,
            created_at_ms: 0,
            deleted: false,
        },
    }
}

fn view() -> ViewSpec {
    ViewSpec {
        id: ViewSpecId::from_u128(1),
        source_note: note("").id,
        label: "Pinned".into(),
        pinned: true,
        referenced_notes: vec![],
        extraction_rules: vec![],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Stack {
            direction: LayoutDirection::Vertical,
            children: vec![],
        },
        controls_state: Default::default(),
    }
}

fn put(replica: &mut SyncReplica, title: &str, now: i64) -> HlcTimestamp {
    let ts = replica.clock().tick(now).unwrap();
    assert!(
        replica
            .apply_local_op(SyncOp::UpsertNote {
                note: note(title),
                ts
            })
            .unwrap()
    );
    ts
}

#[test]
fn clock_breaks_ties_and_advances_past_remote_and_clock_rollback() {
    let a = SyncReplica::new(id(1)).clock().tick(100).unwrap();
    let b = SyncReplica::new(id(2)).clock().tick(100).unwrap();
    assert!(a < b);
    assert!(a.tick(1).unwrap() > b);
    let remote = HlcTimestamp {
        physical_ms: 200,
        logical: u32::MAX,
        replica: id(2),
    };
    assert_eq!(
        a.observe(remote, 150).unwrap(),
        HlcTimestamp {
            physical_ms: 201,
            logical: 0,
            replica: id(1)
        }
    );
    let last = HlcTimestamp {
        physical_ms: i64::MAX,
        ..remote
    };
    assert!(matches!(
        last.tick(i64::MAX),
        Err(SyncError::ClockExhausted)
    ));
}

#[test]
fn two_replicas_converge_and_replay_is_a_noop() {
    let (mut a, mut b) = (SyncReplica::new(id(1)), SyncReplica::new(id(2)));
    put(&mut a, "A", 100);
    let ts = put(&mut b, "B", 100);
    let (from_a, from_b) = (a.export_delta_since(None), b.export_delta_since(None));
    assert_eq!(a.merge_bundle(&from_b).notes_changed, 1);
    assert_eq!(b.merge_bundle(&from_a).notes_changed, 0);
    assert_eq!(a.note_entry(note("").id), Some((ts, Some(&note("B")))));
    assert_eq!(a.note_entry(note("").id), b.note_entry(note("").id));
    assert_eq!(a.merge_bundle(&from_b), MergeSummary::default());
    assert!(a.clock().tick(0).unwrap() > ts);
}

#[test]
fn three_replicas_converge_out_of_order_and_forward_losing_operations() {
    let (mut a, mut b, mut c) = (
        SyncReplica::new(id(1)),
        SyncReplica::new(id(2)),
        SyncReplica::new(id(3)),
    );
    let (first, middle, last) = (
        put(&mut a, "A", 10),
        put(&mut b, "B", 20),
        put(&mut c, "C", 30),
    );
    for r in [&mut a, &mut b, &mut c] {
        let ts = r.clock().tick(0).unwrap();
        r.apply_local_op(SyncOp::UpsertPinnedView { spec: view(), ts })
            .unwrap();
        let ts = r.clock().tick(0).unwrap();
        r.apply_local_op(SyncOp::ReplaceEdges {
            dependent: note("").id,
            dependencies: vec![NoteId(r.clock().replica.0)],
            ts,
        })
        .unwrap();
    }
    let (from_a, from_b, from_c) = (
        a.export_delta_since(None),
        b.export_delta_since(None),
        c.export_delta_since(None),
    );
    a.merge_bundle(&from_c);
    a.merge_bundle(&from_b);
    b.merge_bundle(&from_a);
    b.merge_bundle(&from_c);
    let mut relay = a.export_delta_since(None);
    relay.ops.reverse();
    c.merge_bundle(&relay);
    for r in [&a, &b, &c] {
        assert_eq!(r.note_entry(note("").id), Some((last, Some(&note("C")))));
        assert_eq!(r.view_entry(view().id), c.view_entry(view().id));
        assert_eq!(r.edges_entry(note("").id).unwrap().1, &[NoteId(id(3).0)]);
        assert_eq!(r.edges_entry(note("").id), c.edges_entry(note("").id));
        let all = r.export_delta_since(None);
        assert_eq!(all.ops.len(), 9);
        assert_eq!(all.ops, a.export_delta_since(None).ops);
        assert_eq!(r.export_delta_since(Some(first)).ops.len(), 8);
        assert_eq!(r.export_delta_since(Some(middle)).ops.len(), 5);
        assert_eq!(
            r.export_delta_since(Some(middle)).ops[0]
                .timestamp()
                .logical,
            1
        );
        assert!(
            r.export_delta_since(all.ops.last().map(SyncOp::timestamp))
                .ops
                .is_empty()
        );
    }
}

#[test]
fn tombstones_propagate_and_only_newer_upserts_revive() {
    let (mut a, mut b) = (SyncReplica::new(id(1)), SyncReplica::new(id(2)));
    put(&mut a, "Old", 100);
    let ts = a.clock().tick(100).unwrap();
    a.apply_local_op(SyncOp::UpsertPinnedView { spec: view(), ts })
        .unwrap();
    let before = a.export_delta_since(None);
    let note_id = note("").id;
    let view_id = view().id;
    let deleted_note = a.clock().tick(100).unwrap();
    a.apply_local_op(SyncOp::DeleteNote {
        note_id,
        ts: deleted_note,
    })
    .unwrap();
    let deleted_view = a.clock().tick(100).unwrap();
    a.apply_local_op(SyncOp::DeletePinnedView {
        view_id,
        ts: deleted_view,
    })
    .unwrap();

    let summary = b.merge_bundle(&a.export_delta_since(Some(ts)));
    assert_eq!((summary.notes_changed, summary.views_changed), (1, 1));
    let summary = b.merge_bundle(&before);
    assert_eq!((summary.notes_changed, summary.views_changed), (0, 0));
    assert_eq!(b.note_entry(note_id), Some((deleted_note, None)));
    assert_eq!(b.view_entry(view_id), Some((deleted_view, None)));
    let revived = put(&mut b, "Revived", 0);
    let pinned = b.clock().tick(0).unwrap();
    b.apply_local_op(SyncOp::UpsertPinnedView {
        spec: view(),
        ts: pinned,
    })
    .unwrap();
    a.merge_bundle(&b.export_delta_since(Some(deleted_view)));
    assert_eq!(
        a.note_entry(note_id),
        Some((revived, Some(&note("Revived"))))
    );
    assert_eq!(a.view_entry(view_id), Some((pinned, Some(&view()))));
}

#[test]
fn rejected_bundles_leave_the_replica_unchanged() {
    let (mut a, mut b) = (SyncReplica::new(id(1)), SyncReplica::new(id(2)));
    let baseline = b.clock();
    let reused = put(&mut a, "Valid", 100);
    let mut bundle = a.export_delta_since(None);
    bundle.ops.push(SyncOp::UpsertNote {
        note: note("Conflicting"),
        ts: reused,
    });
    assert_eq!(
        b.merge_bundle(&bundle).error,
        Some(SyncError::ConflictingTimestamp(reused))
    );
    bundle.ops.pop();
    bundle.format_version += 1;
    assert_eq!(
        b.merge_bundle(&bundle).error,
        Some(SyncError::UnsupportedVersion(bundle.format_version))
    );
    assert_eq!(b.clock(), baseline);
    assert!(b.export_delta_since(None).ops.is_empty());
    assert!(b.note_entry(note("").id).is_none());
}
