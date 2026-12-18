use std::cell::RefCell;

use notes_ai::*;
use notes_domain::{Note, NoteId, SyncMeta, ViewPrimitive, ViewSpec};
use serde_json::{Value, json};

fn note() -> Note {
    Note {
        id: NoteId::from_u128(1),
        title: "Sample".into(),
        markdown: "Café: 30\nTaxi: 40".into(),
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 0,
            modified_at_ms: 0,
            deleted: false,
        },
    }
}

fn spec() -> Value {
    json!({
        "id": NoteId::from_u128(99), "source_note": note().id,
        "label": "Total", "pinned": false, "referenced_notes": [],
        "extraction_rules": [], "drift_signature": "expense lines",
        "primitive": {"Metric": {"label": "Total", "value": {"Number": 70}}},
        "controls_state": {}
    })
}

#[test]
fn fenced_specs_parse_and_reject_invalid_source_tree_and_unknown_nested_fields() {
    let parse = |value: Value| {
        ViewSpecCompiler::new(MockProvider(format!(
            "\x60\x60\x60json\n{value}\n\x60\x60\x60"
        )))
        .compile_view_spec(&note(), "total expenses", None, &[])
    };
    assert!(matches!(parse(spec()), Ok(CompileOutcome::Compiled(_))));
    for (path, value) in [
        ("/source_note", json!(NoteId::from_u128(9))),
        (
            "/primitive",
            json!({"Stack": {"direction": "Vertical","children":[{"Stack":{"direction":"Vertical","children":[]}}]}}),
        ),
        (
            "/primitive",
            json!({"Metric": {"label":"Total","value":{"Number": 70},"script":"alert(1)"}}),
        ),
        (
            "/primitive",
            json!({"Metric": {"label":"Total","value":{"Run":"anything"}}}),
        ),
        (
            "/primitive",
            json!({"Metric": {"label":"Total","value":{"NoteText":NoteId::from_u128(2)}}}),
        ),
    ] {
        let mut invalid = spec();
        *invalid.pointer_mut(path).unwrap() = value;
        assert_eq!(parse(invalid), Err(AiError::InvalidViewSpec));
    }
}

struct TrackingProvider(RefCell<Vec<AiRequest>>);
impl AiProvider for TrackingProvider {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        self.0.borrow_mut().push(request.clone());
        let mut response = spec();
        let text = match request.task {
            TaskCategory::ViewRefinement => { response["label"] = json!("Refined"); response.to_string() }
            TaskCategory::DriftRecompilation => { response["drift_signature"] = json!("updated layout"); response.to_string() }
            TaskCategory::NoteDisambiguation => json!({"mention":"Expenses", "candidate_ids":[NoteId::from_u128(3), NoteId::from_u128(2)]}).to_string(),
            _ => response.to_string(),
        };
        Ok(AiResponse { text })
    }
}

#[test]
fn refinement_and_drift_keep_view_identity_and_route_separately() {
    let compiler = ViewSpecCompiler::new(TrackingProvider(RefCell::new(vec![])));
    let mut current: ViewSpec = serde_json::from_value(spec()).unwrap();
    current.pinned = true;
    current.id = notes_domain::ViewSpecId::from_u128(7);
    let refined = compiler
        .refine_view_spec(&current, &note(), "Rename it")
        .unwrap();
    assert_eq!(refined.label, "Refined");
    assert_eq!(refined.id, current.id);
    assert!(refined.pinned);
    let mut updated = note();
    updated.markdown = "new layout".into();
    let drifted = compiler.recompile_on_drift(&current, &updated).unwrap();
    assert_eq!(drifted.drift_signature, "updated layout");
    assert_eq!(drifted.id, current.id);
    assert!(drifted.pinned);
}

#[test]
fn disambiguation_only_offers_original_candidates() {
    let compiler = ViewSpecCompiler::new(TrackingProvider(RefCell::new(vec![])));
    let candidates = vec![
        (NoteId::from_u128(2), "Personal expenses".into()),
        (NoteId::from_u128(3), "Team expenses".into()),
    ];
    assert_eq!(
        compiler
            .compile_view_spec(&note(), "Expenses", None, &candidates)
            .unwrap(),
        CompileOutcome::NeedsDisambiguation {
            mention: "Expenses".into(),
            candidates: candidates.iter().cloned().rev().collect()
        }
    );
    assert_eq!(
        compiler.compile_view_spec(&note(), "Expenses", None, &candidates[..1]),
        Err(AiError::InvalidResponse)
    );
}

#[test]
fn offline_fallback_compiles_a_metric_and_suggests_only_with_valid_selection() {
    let compiler = ViewSpecCompiler::new(AiRouter::default());
    let note = note();
    let outcome = compiler
        .compile_view_spec(&note, "total expenses", None, &[])
        .unwrap();
    assert!(matches!(
        outcome,
        CompileOutcome::Compiled(ViewSpec {
            primitive: ViewPrimitive::Metric { .. },
            pinned: false,
            ..
        })
    ));
    assert_eq!(
        compiler
            .compile_view_spec(&note, "total expenses", None, &[])
            .unwrap(),
        outcome
    );
    assert_eq!(
        compiler.suggest_views(&note, Some(0..9)).unwrap()[0].source_selection,
        Some(0..9)
    );
    assert_eq!(
        compiler.suggest_views(&note, Some(0..4)),
        Err(AiError::InvalidSelection)
    );
}

#[test]
fn parses_prose_wrapped_fenced_and_raw_cli_responses_while_rejecting_invalid_specs() {
    let valid_spec = spec();
    let prose_fenced = format!(
        "Sure! Here is the reactive view for your note:\n\n\x60\x60\x60json\n{valid_spec}\n\x60\x60\x60\n\nHope that helps!"
    );
    assert!(matches!(
        ViewSpecCompiler::new(MockProvider(prose_fenced))
            .compile_view_spec(&note(), "total expenses", None, &[]),
        Ok(CompileOutcome::Compiled(_))
    ));

    let prose_raw = format!(
        "[codex] Analyzing note...\nHere is your compiled ViewSpec:\n{valid_spec}\nDone."
    );
    assert!(matches!(
        ViewSpecCompiler::new(MockProvider(prose_raw))
            .compile_view_spec(&note(), "total expenses", None, &[]),
        Ok(CompileOutcome::Compiled(_))
    ));

    let suggestion_array = json!([{
        "id": "expense-total",
        "label": "Expense total",
        "description": "Sum all expense entries",
        "source_selection": null,
        "view": valid_spec
    }]);
    let prose_suggestions = format!(
        "I analyzed your note and found a useful view:\n\x60\x60\x60json\n{suggestion_array}\n\x60\x60\x60\nLet me know if you want changes."
    );
    let suggestions = ViewSpecCompiler::new(MockProvider(prose_suggestions))
        .suggest_views(&note(), None)
        .unwrap();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].label, "Expense total");

    // Still strictly rejects unknown fields even inside prose-wrapped JSON.
    let mut invalid = spec();
    *invalid.pointer_mut("/primitive").unwrap() =
        json!({"Metric": {"label": "Total", "value": {"Number": 70}, "script": "alert(1)"}});
    let prose_invalid = format!("Here you go:\n{invalid}\nEnjoy!");
    assert_eq!(
        ViewSpecCompiler::new(MockProvider(prose_invalid))
            .compile_view_spec(&note(), "total expenses", None, &[]),
        Err(AiError::InvalidViewSpec)
    );

    // Does not rescue a valid ViewSpec nested inside an invalid outer JSON object.
    let nested_invalid = json!({"wrapper": spec()}).to_string();
    assert_eq!(
        ViewSpecCompiler::new(MockProvider(nested_invalid))
            .compile_view_spec(&note(), "total expenses", None, &[]),
        Err(AiError::InvalidViewSpec)
    );
}

#[test]
fn prompts_include_exact_serde_contract_and_example() {
    let requests = RefCell::new(Vec::new());
    let provider = TrackingProvider(requests);
    let compiler = ViewSpecCompiler::new(&provider);
    let _ = compiler.compile_view_spec(&note(), "simulate discount", None, &[]);
    let recorded = provider.0.borrow();
    let req = recorded.last().unwrap();
    let hint = req.json_schema_hint.as_deref().unwrap();
    for term in [
        "ViewSpec",
        "ExtractionRule",
        "ViewPrimitive",
        "Expr",
        "ControlValue",
        "ButtonAction",
        "ChartKind",
        "CompareOp",
        "Suggestion",
        "Slider",
        "source_note",
    ] {
        assert!(hint.contains(term), "schema hint missing {term}");
    }
}
