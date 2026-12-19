use super::*;
use notes_domain::{Expr, SyncMeta, ViewPrimitive, ViewSpecId};
use notes_eval::EvalValue;

fn id(value: u128) -> NoteId {
    NoteId::from_u128(value)
}

fn note(value: u128, title: &str, markdown: &str) -> Note {
    Note {
        id: id(value),
        title: title.into(),
        markdown: markdown.into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 2,
            modified_at_ms: 3,
            deleted: false,
        },
    }
}

#[test]
fn updates_visible_dependents_after_their_prerequisites() {
    let mut engine = DendriteWebEngine::default();
    engine.upsert_note(note(1, "Other", ""));
    engine.upsert_note(note(2, "Monthly budget", "total = 4 * 5"));
    engine.upsert_note(note(3, "Summary", ""));
    engine.upsert_note(note(4, "Budget draft", ""));
    assert_eq!(
        engine
            .lookup_titles("@BUDGET")
            .iter()
            .map(|n| n.id)
            .collect::<Vec<_>>(),
        [id(2), id(4)]
    );
    assert!(engine.set_dependencies(id(3), vec![id(2)]));

    let spec = ViewSpec {
        id: ViewSpecId::from_u128(1),
        source_note: id(3),
        label: "Total".into(),
        pinned: false,
        referenced_notes: vec![id(2)],
        extraction_rules: vec![],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Metric {
            label: "Budget".into(),
            value: Expr::NoteVar {
                note_id: id(2),
                var: "total".into(),
            },
            unit: None,
        },
        controls_state: Default::default(),
    };
    let metric = |value| {
        Ok(EvaluatedView::Metric {
            label: "Budget".into(),
            value: EvalValue::Number(value),
            unit: None,
        })
    };
    assert_eq!(engine.recompute(&[id(3)], 2), [id(2), id(3)]);
    assert_eq!(engine.evaluate_view(&spec, Default::default()), metric(20.));
    assert_eq!(engine.annotations(id(2)).unwrap()[0].value, Some(20.));

    engine.upsert_note(note(2, "Monthly budget", "total = 6 * 5"));
    assert_eq!(engine.annotations(id(2)), None);
    assert_eq!(engine.export_note_markdown(id(2)), Some("total = 6 * 5"));
    assert_eq!(engine.recompute(&[id(3)], 1), [id(2)]);
    assert_eq!(engine.recompute(&[id(3)], 1), [id(3)]);
    assert_eq!(engine.evaluate_view(&spec, Default::default()), metric(30.));
    assert_eq!(engine.recompute(&[], usize::MAX), [id(1), id(4)]);

    engine.upsert_note(note(2, "Monthly budget", "total = 1 / 0"));
    assert_eq!(
        engine.evaluate_view(&spec, Default::default()),
        Err(EvalError::MissingNoteVariable(id(2), "total".into()))
    );
}

#[test]
fn diagnostics_do_not_prevent_progress_and_disappear_when_an_edge_is_removed() {
    let mut engine = DendriteWebEngine::default();
    engine.upsert_note(note(1, "A", ""));
    engine.upsert_note(note(2, "B", ""));
    engine.set_dependencies(id(1), vec![id(2)]);
    engine.set_dependencies(id(2), vec![id(1)]);
    assert_eq!(engine.cycle_diagnostics()[0].path, [id(1), id(2), id(1)]);
    let mut processed = engine.recompute(&[id(1)], usize::MAX);
    processed.sort_by_key(|id| id.0);
    assert_eq!(processed, [id(1), id(2)]);
    assert!(engine.recompute(&[], usize::MAX).is_empty());
    engine.set_dependencies(id(2), vec![]);
    assert!(engine.cycle_diagnostics().is_empty());
    assert_eq!(engine.recompute(&[id(1)], usize::MAX), [id(2), id(1)]);
}

#[test]
fn previews_selected_suggestions_without_changing_source_and_detects_drift() {
    let mut engine = DendriteWebEngine::default();
    let checklist = "- [ ] one\n- [x] two\n- [ ] three\n";
    let markdown = format!("{checklist}- [x] outside\n");
    engine.upsert_note(note(1, "Plan", &markdown));
    let suggestions = engine.suggestions(id(1), Some(0..checklist.len()));
    assert_eq!(suggestions.len(), 1);
    let suggestion = &suggestions[0];
    let Ok(EvaluatedView::Checklist { items }) = engine.evaluate_suggestion(suggestion).unwrap()
    else {
        panic!("expected checklist");
    };
    assert_eq!(items.len(), 3);
    assert!(items[1].checked);
    assert_eq!(engine.export_note_markdown(id(1)), Some(markdown.as_str()));
    assert!(!engine.detect_drift(&suggestion.view).unwrap().drifted);

    engine.upsert_note(note(1, "Plan", "Replaced by prose."));
    assert!(engine.detect_drift(&suggestion.view).unwrap().drifted);
    assert!(engine.evaluate_suggestion(suggestion).is_none());
}

#[test]
fn snapshots_round_trip_notes_sync_metadata_and_edges_without_persisting_caches() {
    let first = note(1, "Café", "2 + 7 =\r\n");
    let second = note(2, "Report", "");
    let mut deleted = note(3, "Deleted", "hidden");
    deleted.sync.deleted = true;
    let mut engine = DendriteWebEngine::default();
    for entry in [&second, &deleted, &first] {
        engine.upsert_note(entry.clone());
    }
    engine.set_dependencies(id(2), vec![id(1)]);
    engine.recompute(&[], usize::MAX);

    let bytes = engine.serialize_snapshot();
    let mut restored = DendriteWebEngine::from_snapshot(&bytes).unwrap();
    assert_eq!(restored.note(id(1)), Some(&first));
    assert_eq!(restored.note(id(2)), Some(&second));
    assert_eq!(restored.note(id(3)), None);
    assert_eq!(restored.annotations(id(1)), None);
    assert_eq!(restored.serialize_snapshot(), bytes);
    assert_eq!(restored.recompute(&[id(2)], 2), [id(1), id(2)]);
    assert_eq!(restored.annotations(id(1)).unwrap()[0].value, Some(9.));
    for end in 0..bytes.len() {
        assert!(DendriteWebEngine::from_snapshot(&bytes[..end]).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(DendriteWebEngine::from_snapshot(&trailing).is_err());
}

#[test]
fn tombstones_invalidate_dependents_without_remaining_in_cycles() {
    let mut engine = DendriteWebEngine::default();
    let mut first = note(1, "First", "");
    engine.upsert_note(first.clone());
    engine.upsert_note(note(2, "Second", ""));
    engine.set_dependencies(id(1), vec![id(2)]);
    engine.set_dependencies(id(2), vec![id(1)]);
    engine.recompute(&[], usize::MAX);
    first.sync.deleted = true;
    engine.upsert_note(first.clone());
    assert!(engine.cycle_diagnostics().is_empty());
    assert_eq!(engine.lookup_titles("@first"), Vec::<&Note>::new());
    assert_eq!(engine.recompute(&[id(2)], usize::MAX), [id(1), id(2)]);
    first.sync.deleted = false;
    engine.upsert_note(first);
    assert_eq!(engine.cycle_diagnostics().len(), 1);
}
