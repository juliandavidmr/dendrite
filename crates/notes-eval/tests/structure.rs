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

#[test]
fn generates_deterministic_table_and_simulator_suggestions_that_evaluate() {
    let note_id = NoteId::from_u128(40);
    let table_md = "# Presupuesto Q3\n\n| Área | Presupuesto | Gastado | Estado |\n| --- | --- | --- | --- |\n| Infra | 4500 | 3200 | Activo |\n| Diseño | 2800 | 2600 | Activo |\n| Marketing | 6000 | 1500 | Pendiente |\n| QA | 1900 | 1900 | Cerrado |\n";
    let table_suggs = detect_suggestion_opportunities(note_id, table_md, None);
    assert_eq!(table_suggs.len(), 1);
    assert_eq!(table_suggs[0].label, "Explore table & chart");
    let mut ctx = EvalContext::default();
    ctx.note_texts.insert(note_id, table_md.into());
    let EvaluatedView::Stack { children, .. } = evaluate_view(&table_suggs[0].view, &ctx).unwrap()
    else {
        panic!("expected stack");
    };
    assert!(matches!(
        &children[1],
        EvaluatedView::Table { rows, .. } if rows.len() == 4
    ));
    assert!(matches!(
        &children[2],
        EvaluatedView::SimpleChart { points, .. } if points.len() == 4
    ));

    let pizza_md = "# Masa de pizza\n\nHarina (kg): 1.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\nHarina por porción = 1.2 / Porciones\n";
    let pizza_suggs = detect_suggestion_opportunities(note_id, pizza_md, None);
    assert_eq!(pizza_suggs.len(), 2);
    assert_eq!(pizza_suggs[0].label, "Live simulator");
    let mut pizza_ctx = EvalContext::default();
    pizza_ctx.note_texts.insert(note_id, pizza_md.into());
    assert!(evaluate_view(&pizza_suggs[0].view, &pizza_ctx).is_ok());
    assert!(evaluate_view(&pizza_suggs[1].view, &pizza_ctx).is_ok());

    let finance_md = "Tengo $30 millones ahorrados.\n\nGastos mensuales:\n- Arriendo: $820.000\n- Alimentación: $500.000\n- Servicios: $250.000\n- Transporte: $200.000\n";
    let fin_suggs = detect_suggestion_opportunities(note_id, finance_md, None);
    assert_eq!(fin_suggs.len(), 2);
    assert_eq!(fin_suggs[1].label, "Expense breakdown");
    let mut fin_ctx = EvalContext::default();
    fin_ctx.note_texts.insert(note_id, finance_md.into());
    assert!(evaluate_view(&fin_suggs[0].view, &fin_ctx).is_ok());
    assert!(evaluate_view(&fin_suggs[1].view, &fin_ctx).is_ok());
}

#[test]
fn suggestions_report_the_note_lines_they_come_from() {
    let note = NoteId::from_u128(2);
    let checklist = "# Meds\n\nIntro\n- [ ] One\n- [x] Two\n- [ ] Three\n";
    let found = detect_suggestion_opportunities(note, checklist, None);
    assert_eq!(found[0].origin_lines, [3, 4, 5]);

    // A selection is scanned on its own; its lines are reported in note coordinates.
    let start = "# Meds\n\nIntro\n".len();
    let found = detect_suggestion_opportunities(note, checklist, Some(start..checklist.len()));
    assert_eq!(found[0].origin_lines, [3, 4, 5]);

    let table = "# Q3\n\n| Área | Monto |\n| --- | --- |\n| Infra | 4500 |\n| QA | 1900 |\n\nfin\n";
    let found = detect_suggestion_opportunities(note, table, None);
    assert_eq!(found[0].origin_lines, [2, 3, 4, 5]);
}
