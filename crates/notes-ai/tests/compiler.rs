use std::cell::RefCell;

use notes_ai::*;
use notes_domain::{InlineCalcKind, Note, NoteId, SyncMeta, ViewPrimitive, ViewSpec};
use serde_json::{Value, json};

fn note() -> Note {
    Note {
        id: NoteId::from_u128(1),
        title: "Sample".into(),
        markdown: "Café: 30\nTaxi: 40".into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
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
        ViewSpecCompiler::new(MockProvider(prose_fenced)).compile_view_spec(
            &note(),
            "total expenses",
            None,
            &[]
        ),
        Ok(CompileOutcome::Compiled(_))
    ));

    let prose_raw =
        format!("[codex] Analyzing note...\nHere is your compiled ViewSpec:\n{valid_spec}\nDone.");
    assert!(matches!(
        ViewSpecCompiler::new(MockProvider(prose_raw)).compile_view_spec(
            &note(),
            "total expenses",
            None,
            &[]
        ),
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
        ViewSpecCompiler::new(MockProvider(prose_invalid)).compile_view_spec(
            &note(),
            "total expenses",
            None,
            &[]
        ),
        Err(AiError::InvalidViewSpec)
    );

    // Does not rescue a valid ViewSpec nested inside an invalid outer JSON object.
    let nested_invalid = json!({"wrapper": spec()}).to_string();
    assert_eq!(
        ViewSpecCompiler::new(MockProvider(nested_invalid)).compile_view_spec(
            &note(),
            "total expenses",
            None,
            &[]
        ),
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
        "CompiledInlineCalc",
        "InlineCalcKind",
        "ProactiveAnalysis",
        "Slider",
        "source_note",
    ] {
        assert!(hint.contains(term), "schema hint missing {term}");
    }
}

#[test]
fn analyze_note_decodes_inline_calcs_and_suggestions_and_sends_numbered_lines() {
    let payload = json!({
        "inline_calcs": [
            {
                "line": 1,
                "formula": "30 + 40",
                "display": "$70",
                "value": 70.0,
                "extraction_rules": [
                    {"KeyValueNumbers": {"pattern": "", "output_var": "expenses"}}
                ],
                "expr": {"Sum": {"Var": "expenses"}}
            }
        ],
        "suggestions": [
            {
                "id": "expense-total",
                "label": "Expense total",
                "description": "Sum all expense entries",
                "source_selection": null,
                "view": spec()
            }
        ]
    });

    struct CapturingProvider {
        response: String,
        requests: RefCell<Vec<AiRequest>>,
    }
    impl AiProvider for CapturingProvider {
        fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
            self.requests.borrow_mut().push(request.clone());
            Ok(AiResponse {
                text: self.response.clone(),
            })
        }
    }

    let provider = CapturingProvider {
        response: format!("```json\n{payload}\n```"),
        requests: RefCell::new(Vec::new()),
    };
    let compiler = ViewSpecCompiler::new(&provider);
    let analysis = compiler.analyze_note(&note(), None).unwrap();

    assert_eq!(analysis.inline_calcs.len(), 1);
    assert_eq!(analysis.inline_calcs[0].line, 1);
    assert_eq!(analysis.inline_calcs[0].formula, "30 + 40");
    assert_eq!(analysis.inline_calcs[0].display, "$70");
    assert_eq!(analysis.inline_calcs[0].value, Some(70.0));
    assert_eq!(analysis.inline_calcs[0].extraction_rules.len(), 1);
    assert!(analysis.inline_calcs[0].expr.is_some());
    assert_eq!(analysis.suggestions.len(), 1);
    assert_eq!(analysis.suggestions[0].label, "Expense total");

    let recorded = provider.requests.borrow();
    let req = recorded.last().unwrap();
    let user_json: Value = serde_json::from_str(&req.user_prompt).unwrap();
    assert_eq!(
        user_json["numbered_lines"].as_str(),
        Some("0: Café: 30\n1: Taxi: 40")
    );
}

#[test]
fn analyze_note_filters_out_of_bounds_and_invalid_inline_calcs() {
    let payload = json!({
        "inline_calcs": [
            {
                "line": 0,
                "formula": "30 USD in COP",
                "display": "$120.000 COP",
                "value": 120000.0
            },
            {
                "line": 5,
                "formula": "out of bounds",
                "display": "$999",
                "value": 999.0
            },
            {
                "line": 1,
                "formula": "   ",
                "display": "$40",
                "value": 40.0
            },
            {
                "line": 1,
                "formula": "40",
                "display": "  ",
                "value": 40.0
            },
            {
                "line": 0,
                "formula": "duplicate line 0",
                "display": "$99",
                "value": 99.0
            }
        ],
        "suggestions": []
    });

    let compiler = ViewSpecCompiler::new(MockProvider(payload.to_string()));
    let analysis = compiler.analyze_note(&note(), None).unwrap();
    assert_eq!(analysis.inline_calcs.len(), 1);
    assert_eq!(analysis.inline_calcs[0].line, 0);
    assert_eq!(analysis.inline_calcs[0].display, "$120.000 COP");
    assert!(analysis.suggestions.is_empty());
}

#[test]
fn analyze_note_drops_malformed_items_instead_of_failing_the_whole_analysis() {
    let suggestion = |id: &str, view: Value| json!({"id": id, "label": id, "description": "", "source_selection": null, "view": view});
    let mut foreign = spec();
    *foreign.pointer_mut("/source_note").unwrap() = json!(NoteId::from_u128(9));
    let mut scripted = spec();
    *scripted.pointer_mut("/primitive").unwrap() =
        json!({"Metric": {"label": "Total", "value": {"Number": 70}, "script": "alert(1)"}});
    let payload = json!({
        "inline_calcs": [
            {"line": 0, "formula": "30", "display": "$30", "value": 30.0},
            {"line": 1, "formula": "40", "display": "$40", "value": 40.0, "confidence": 0.9},
            {"line": 1, "kind": "Guess", "formula": "40", "display": "$40"}
        ],
        "suggestions": [
            suggestion("kept", spec()),
            suggestion("kept", spec()),
            suggestion("foreign-note", foreign),
            suggestion("unknown-field", scripted),
            {"id": "no-view", "label": "No view"}
        ]
    });
    let compiler = ViewSpecCompiler::new(MockProvider(format!(
        "Here it is:\n\x60\x60\x60json\n{payload}\n\x60\x60\x60"
    )));
    let analysis = compiler.analyze_note(&note(), None).unwrap();
    assert_eq!(analysis.inline_calcs.len(), 1);
    assert_eq!(analysis.inline_calcs[0].display, "$30");
    let ids: Vec<_> = analysis.suggestions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["kept"]);
}

#[test]
fn analyze_note_still_rejects_responses_that_are_not_an_analysis() {
    for response in [
        "not json at all".to_string(),
        json!({"wrapper": {"inline_calcs": [], "suggestions": []}}).to_string(),
        json!({"inline_calcs": [], "suggestions": [], "extra": true}).to_string(),
        json!({"inline_calcs": "none"}).to_string(),
    ] {
        assert_eq!(
            ViewSpecCompiler::new(MockProvider(response.clone())).analyze_note(&note(), None),
            Err(AiError::InvalidResponse),
            "{response}"
        );
    }
}

#[test]
fn analyze_note_falls_back_from_bare_suggestion_array() {
    let bare_array = json!([
        {
            "id": "expense-total",
            "label": "Expense total",
            "description": "Sum all expense entries",
            "source_selection": null,
            "view": spec()
        }
    ]);
    let compiler = ViewSpecCompiler::new(MockProvider(bare_array.to_string()));
    let analysis = compiler.analyze_note(&note(), None).unwrap();
    assert!(analysis.inline_calcs.is_empty());
    assert_eq!(analysis.suggestions.len(), 1);
    assert_eq!(analysis.suggestions[0].id, "expense-total");
    assert_eq!(analysis.suggestions[0].label, "Expense total");
}

#[test]
fn analyze_note_decodes_equality_projection_and_notice_kinds() {
    let recipe_note = Note {
        id: NoteId::from_u128(10),
        title: "Pancakes".into(),
        markdown: "Pancakes para 4 personas:\n- 200 g harina\n- 2 huevos\nQuiero hacer para 10 personas.\nTotal costo: cinco mil más tres mil".into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 0,
            modified_at_ms: 0,
            deleted: false,
        },
    };
    let payload = json!({
        "inline_calcs": [
            {
                "line": 0,
                "kind": "Notice",
                "formula": "10 / 4 = 2.5",
                "display": "×2.5 para 10 personas",
                "value": 2.5
            },
            {
                "line": 1,
                "kind": "Projection",
                "formula": "200 g × 2.5",
                "display": "500 g",
                "value": 500.0
            },
            {
                "line": 2,
                "kind": "Projection",
                "formula": "2 huevos × 2.5",
                "display": "5 huevos",
                "value": 5.0
            },
            {
                "line": 4,
                "formula": "5000 + 3000",
                "display": "$8.000",
                "value": 8000.0
            }
        ],
        "suggestions": []
    });

    let compiler = ViewSpecCompiler::new(MockProvider(payload.to_string()));
    let analysis = compiler.analyze_note(&recipe_note, None).unwrap();
    assert_eq!(analysis.inline_calcs.len(), 4);

    assert_eq!(analysis.inline_calcs[0].line, 0);
    assert_eq!(analysis.inline_calcs[0].kind, InlineCalcKind::Notice);
    assert_eq!(analysis.inline_calcs[0].display, "×2.5 para 10 personas");

    assert_eq!(analysis.inline_calcs[1].line, 1);
    assert_eq!(analysis.inline_calcs[1].kind, InlineCalcKind::Projection);
    assert_eq!(analysis.inline_calcs[1].display, "500 g");

    assert_eq!(analysis.inline_calcs[2].line, 2);
    assert_eq!(analysis.inline_calcs[2].kind, InlineCalcKind::Projection);
    assert_eq!(analysis.inline_calcs[2].display, "5 huevos");

    // Omitted `kind` defaults to `InlineCalcKind::Equality`.
    assert_eq!(analysis.inline_calcs[3].line, 4);
    assert_eq!(analysis.inline_calcs[3].kind, InlineCalcKind::Equality);
    assert_eq!(analysis.inline_calcs[3].display, "$8.000");
}

#[test]
fn prompts_include_bindable_inputs_source_binding_field_and_anchor_line() {
    let requests = RefCell::new(Vec::new());
    let provider = TrackingProvider(requests);
    let compiler = ViewSpecCompiler::new(&provider);
    let _ = compiler.compile_view_spec(&note(), "simulate expenses", None, &[]);
    let recorded = provider.0.borrow();
    let req = recorded.last().unwrap();
    let hint = req.json_schema_hint.as_deref().unwrap();
    for term in ["SourceBinding", "anchor_line", "Field", "bindable_inputs"] {
        assert!(hint.contains(term), "schema hint missing {term}");
    }
    let user_json: Value = serde_json::from_str(&req.user_prompt).unwrap();
    let inputs = user_json["bindable_inputs"]["inputs"]
        .as_array()
        .expect("bindable_inputs.inputs must be an array");
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0]["key"], "café");
    assert_eq!(inputs[1]["key"], "taxi");
}

#[test]
fn dry_run_filters_broken_suggestions_and_allows_linked_candidate_refs() {
    use std::collections::HashMap;

    let broken = json!({
        "id": "broken-metric",
        "label": "Broken",
        "description": "References missing var",
        "source_selection": null,
        "view": {
            "id": NoteId::from_u128(201),
            "source_note": note().id,
            "label": "Broken",
            "pinned": false,
            "referenced_notes": [],
            "extraction_rules": [],
            "drift_signature": "",
            "anchor_line": null,
            "primitive": {"Metric": {"label": "Missing", "value": {"Var": "does_not_exist"}}},
            "controls_state": {}
        }
    });
    let valid = json!({
        "id": "valid-metric",
        "label": "Valid",
        "description": "Static total",
        "source_selection": null,
        "view": spec()
    });
    let payload = json!({
        "inline_calcs": [],
        "suggestions": [broken, valid]
    });
    let analysis = ViewSpecCompiler::new(MockProvider(payload.to_string()))
        .analyze_note(&note(), None)
        .unwrap();
    assert_eq!(analysis.suggestions.len(), 1);
    assert_eq!(analysis.suggestions[0].id, "valid-metric");

    // Cross-note suggestion referencing a supplied candidate note passes dry-run.
    let rates_id = NoteId::from_u128(77);
    let mut texts = HashMap::new();
    texts.insert(rates_id, "Hora desarrollo: 85\n".into());
    let linked_payload = json!({
        "inline_calcs": [],
        "suggestions": [{
            "id": "linked-quote",
            "label": "Quote",
            "description": "Uses linked rates",
            "source_selection": null,
            "view": {
                "id": NoteId::from_u128(202),
                "source_note": note().id,
                "label": "Quote",
                "pinned": false,
                "referenced_notes": [rates_id],
                "extraction_rules": [],
                "drift_signature": "",
                "anchor_line": 0,
                "primitive": {
                    "Metric": {
                        "label": "Rate",
                        "value": {"NoteVar": {"note_id": rates_id, "var": "Hora desarrollo"}},
                        "unit": "$"
                    }
                },
                "controls_state": {}
            }
        }]
    });
    let linked_analysis = ViewSpecCompiler::new(MockProvider(linked_payload.to_string()))
        .analyze_note_with_candidates(&note(), None, &[(rates_id, "Tarifas".into())], &texts)
        .unwrap();
    assert_eq!(linked_analysis.suggestions.len(), 1);
    assert_eq!(
        linked_analysis.suggestions[0].view.referenced_notes,
        vec![rates_id]
    );
}

#[test]
fn sanitizes_hallucinated_table_columns_and_accepts_live_luna_outputs() {
    let budget_note = Note {
        id: NoteId::from_u128(300),
        title: "Presupuesto Q3".into(),
        markdown: "# Presupuesto Q3\n\n| Área | Presupuesto | Gastado | Estado |\n| --- | --- | --- | --- |\n| Infra | 4500 | 3200 | Activo |\n".into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 0,
            modified_at_ms: 0,
            deleted: false,
        },
    };
    let budget_payload = json!({
        "inline_calcs": [],
        "suggestions": [{
            "id": "q3-budget-breakdown",
            "label": "Presupuesto Q3",
            "description": "Compara presupuesto y gasto por área.",
            "source_selection": null,
            "view": {
                "id": NoteId::from_u128(301),
                "source_note": budget_note.id,
                "label": "Presupuesto y gasto por área",
                "pinned": false,
                "referenced_notes": [],
                "extraction_rules": [{"TableRows": {"columns": ["Área", "Presupuesto", "Gastado", "Estado"], "output_var": "rows"}}],
                "drift_signature": "table",
                "anchor_line": 2,
                "primitive": {
                    "Table": {
                        "columns": [
                            {"field": "Área", "label": "Área"},
                            {"field": "Saldo", "label": "Saldo restante"},
                            {"field": "Presupuesto", "label": "Presupuesto"}
                        ],
                        "rows": {"Var": "rows"},
                        "sort_by": "Saldo",
                        "descending": false
                    }
                },
                "controls_state": {}
            }
        }]
    });
    let budget_analysis = ViewSpecCompiler::new(MockProvider(budget_payload.to_string()))
        .analyze_note(&budget_note, None)
        .unwrap();
    assert_eq!(budget_analysis.suggestions.len(), 1);
    let ViewPrimitive::Table {
        columns, sort_by, ..
    } = &budget_analysis.suggestions[0].view.primitive
    else {
        panic!("expected Table");
    };
    assert_eq!(columns.len(), 2);
    assert!(columns.iter().all(|c| c.field != "Saldo"));
    assert_eq!(sort_by, &None);

    let pizza_note = Note {
        id: NoteId::from_u128(310),
        title: "Masa de pizza".into(),
        markdown:
            "# Masa de pizza\n\nHarina (kg): 1.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\n"
                .into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 0,
            modified_at_ms: 0,
            deleted: false,
        },
    };
    let pizza_payload = json!({
        "inline_calcs": [],
        "suggestions": [{
            "id": "pizza-dough-scaler",
            "label": "Escalar receta",
            "description": "Ajusta porciones",
            "source_selection": null,
            "view": {
                "id": NoteId::from_u128(311),
                "source_note": pizza_note.id,
                "label": "Escalador",
                "pinned": false,
                "referenced_notes": [],
                "extraction_rules": [],
                "drift_signature": "pizza",
                "anchor_line": 5,
                "primitive": {
                    "Stack": {
                        "direction": "Vertical",
                        "children": [
                            {"TextInput": {"id": "portions", "label": "Porciones", "placeholder": "", "default_value": "4", "bind": {"Key": "porciones"}}},
                            {"Metric": {"label": "Harina", "value": {"Mul": [{"Number": 1.2}, {"Div": [{"Control": "portions"}, {"Number": 4.0}]}]}, "unit": "kg"}}
                        ]
                    }
                },
                "controls_state": {}
            }
        }]
    });
    let pizza_analysis = ViewSpecCompiler::new(MockProvider(pizza_payload.to_string()))
        .analyze_note(&pizza_note, None)
        .unwrap();
    assert_eq!(pizza_analysis.suggestions.len(), 1);

    let finance_note = Note {
        id: NoteId::from_u128(320),
        title: "Finanzas".into(),
        markdown: "Tengo $30 millones ahorrados.\n- Arriendo: $820.000\n- Alimentación: $500.000\n"
            .into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 0,
            modified_at_ms: 0,
            deleted: false,
        },
    };
    let finance_payload = json!({
        "inline_calcs": [],
        "suggestions": [{
            "id": "runway-sim",
            "label": "Simular ahorros",
            "description": "Duración",
            "source_selection": null,
            "view": {
                "id": NoteId::from_u128(321),
                "source_note": finance_note.id,
                "label": "Simulador",
                "pinned": false,
                "referenced_notes": [],
                "extraction_rules": [{"KeyValueNumbers": {"pattern": "- ", "output_var": "gastos"}}],
                "drift_signature": "finance",
                "anchor_line": 2,
                "primitive": {
                    "Metric": {
                        "label": "Duración",
                        "value": {"Div": [{"Number": 30000000.0}, {"Sum": {"Var": "gastos"}}]},
                        "unit": "meses"
                    }
                },
                "controls_state": {}
            }
        }]
    });
    let finance_analysis = ViewSpecCompiler::new(MockProvider(finance_payload.to_string()))
        .analyze_note(&finance_note, None)
        .unwrap();
    assert_eq!(finance_analysis.suggestions.len(), 1);
}

#[test]
fn analyze_note_skips_lines_dendrite_already_calculates() {
    let note = Note {
        id: NoteId::from_u128(11),
        title: "Budget".into(),
        markdown:
            "Budget\nrent = 1200\nfood = 300\nTotal: rent + food =\nHow much is left of 2000?"
                .into(),
        document: None,
        folder_id: None,
        parent_note_id: None,
        sync: SyncMeta {
            revision: 1,
            created_at_ms: 0,
            modified_at_ms: 0,
            deleted: false,
        },
    };
    let payload = json!({
        "inline_calcs": [
            {"line": 3, "kind": "Equality", "formula": "1200 + 300", "display": "1500", "value": 1500.0},
            {"line": 4, "kind": "Equality", "formula": "2000 - 1500", "display": "500", "value": 500.0}
        ],
        "suggestions": []
    });
    struct CapturingProvider {
        response: String,
        requests: RefCell<Vec<AiRequest>>,
    }
    impl AiProvider for CapturingProvider {
        fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
            self.requests.borrow_mut().push(request.clone());
            Ok(AiResponse {
                text: self.response.clone(),
            })
        }
    }
    let provider = CapturingProvider {
        response: payload.to_string(),
        requests: RefCell::new(Vec::new()),
    };
    let compiler = ViewSpecCompiler::new(&provider);
    let analysis = compiler.analyze_note(&note, None).unwrap();
    assert_eq!(
        analysis
            .inline_calcs
            .iter()
            .map(|c| c.line)
            .collect::<Vec<_>>(),
        [4],
        "the locally calculated line is dropped, the question is kept"
    );
    let request = provider.requests.borrow().last().cloned().unwrap();
    let input: serde_json::Value = serde_json::from_str(&request.user_prompt).unwrap();
    assert_eq!(input["computed_lines"], json!([1, 2, 3]));
    assert!(request.json_schema_hint.unwrap().contains("computed_lines"));
    assert!(
        input["note"]
            .get("document")
            .is_none_or(serde_json::Value::is_null),
        "the block tree is not sent to the model"
    );
}
