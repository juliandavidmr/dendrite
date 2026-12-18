use notes_domain::NoteId;
use notes_eval::{
    EvalContext, EvaluatedView, compute_drift_signature, detect_drift,
    detect_suggestion_opportunities, evaluate_view,
};

#[test]
fn treats_value_edits_as_stable_and_signals_a_shape_switch() {
    let signature = compute_drift_signature("rent: 900\nfood: 200\ntravel: 80");
    assert!(!detect_drift(&signature, "rent: 920\nfood: 250\ntravel: 100").drifted);
    assert!(detect_drift(&signature, "- [ ] rent\n- [x] food\n- [ ] travel").drifted);
    assert!(detect_drift(&signature, "rent: 900").drifted);
}

#[test]
fn only_suggests_for_a_valid_selection_with_enough_items() {
    let source = "Café\n- [ ] One\n- [x] Two\n- [ ] Three\n";
    let note = NoteId::from_u128(1);
    assert!(detect_suggestion_opportunities(note, source, Some(4..source.len())).is_empty());
    let range = "Café\n".len()..source.len();
    let result = detect_suggestion_opportunities(note, source, Some(range.clone()));
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].source_selection, Some(range.clone()));
    let mut ctx = EvalContext::default();
    ctx.note_texts.insert(note, source[range].to_owned());
    let EvaluatedView::Checklist { items } = evaluate_view(&result[0].view, &ctx).unwrap() else {
        panic!("expected checklist suggestion");
    };
    assert_eq!(
        items.iter().map(|item| item.checked).collect::<Vec<_>>(),
        [false, true, false]
    );
}
