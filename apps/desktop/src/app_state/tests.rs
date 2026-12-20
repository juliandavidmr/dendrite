use super::*;
use notes_ai::CompileOutcome;
use notes_domain::TaskCategory;

fn app() -> Desktop {
    Desktop::new(SqliteNoteStore::open(":memory:").unwrap()).unwrap()
}

#[test]
fn inline_calculations_ignore_block_marks_and_keep_markdown_anchors() {
    let mut app = app();
    app.create().unwrap();
    let doc = BlockDocument::from_markdown("💡\n2 + **2** =");
    app.stage_document(doc).unwrap();
    let note = app.note.as_ref().unwrap();
    assert_eq!(note.markdown, "💡\n2 + **2** =");

    let rows = block_annotations(note, &[], &InlineCalcSnapshot::default(), false);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].display, "4");
    assert_eq!(rows[0].line, 1);
    assert_eq!(rows[0].anchor_byte, note.markdown.len());
}

#[test]
fn note_edits_update_search_and_delete_removes_result() {
    let mut app = app();
    app.create().unwrap();
    app.edit("Budget\n\n2 + 3 =".into()).unwrap();
    let id = app.note.as_ref().unwrap().id;
    assert_eq!(app.notes("Budget").unwrap(), vec![(id, "Budget".into())]);
    assert_eq!(
        annotate(&app.note.as_ref().unwrap().markdown)[0].display,
        "5"
    );
    app.delete().unwrap();
    assert!(app.notes("Budget").unwrap().is_empty());
}

#[test]
fn mutual_links_invalidate_dependents_without_reporting_a_cycle() {
    let mut app = app();
    app.create().unwrap();
    let a = app.note.as_ref().unwrap().id;
    app.create().unwrap();
    let b = app.note.as_ref().unwrap().id;
    app.edit(format!("[A](dendrite:{})", a.0)).unwrap();
    app.open(a).unwrap();
    app.edit(format!("[B](dendrite:{})", b.0)).unwrap();
    assert!(
        app.graph.is_dirty(b),
        "links still invalidate the linking note"
    );
    assert!(
        app.cycles.is_empty(),
        "A → B → A links are navigation, not a cycle"
    );
    let reloaded = Desktop::new(app.store).unwrap();
    assert!(reloaded.cycles.is_empty());
}

#[test]
fn views_reading_each_other_report_a_cycle_that_survives_reload() {
    use notes_domain::{Expr, ViewPrimitive};
    let mut app = app();
    app.create().unwrap();
    let a = app.note.clone().unwrap();
    app.create().unwrap();
    let b = app.note.clone().unwrap();
    for (dependent, dependency) in [(&b, a.id), (&a, b.id)] {
        app.open(dependent.id).unwrap();
        let CompileOutcome::Compiled(mut spec) = compiler(Default::default())
            .compile_view_spec(dependent, "table", None, &[])
            .unwrap()
        else {
            panic!()
        };
        spec.referenced_notes = vec![dependency];
        spec.primitive = ViewPrimitive::Metric {
            label: "Other".into(),
            unit: None,
            value: Expr::NoteText(dependency),
        };
        app.install(spec).unwrap();
        app.pin(true).unwrap();
    }
    assert!(
        !app.cycles.is_empty(),
        "views reading each other's values form a cycle"
    );
    let reloaded = Desktop::new(app.store).unwrap();
    assert!(!reloaded.cycles.is_empty());
}

#[test]
fn pinned_view_round_trips_and_only_apply_changes_text() {
    let mut app = app();
    app.create().unwrap();
    app.edit("Budget\n\nLunch: 10".into()).unwrap();
    let note = app.note.clone().unwrap();
    let CompileOutcome::Compiled(mut spec) = compiler(Default::default())
        .compile_view_spec(&note, "total", None, &[])
        .unwrap()
    else {
        panic!()
    };
    spec.drift_signature = notes_eval::compute_drift_signature(&note.markdown);
    app.install(spec).unwrap();
    app.pin(true).unwrap();
    app.edit("Budget\n\nDinner: 30".into()).unwrap();
    assert!(app.drift());
    app.dismiss().unwrap();
    app.open(note.id).unwrap();
    assert!(app.view.as_ref().unwrap().pinned);
    assert_eq!(app.note.as_ref().unwrap().markdown, "Budget\n\nDinner: 30");
    app.apply().unwrap();
    assert!(app.note.as_ref().unwrap().markdown.contains("30"));
    app.pin(false).unwrap();
    app.open(note.id).unwrap();
    assert!(app.view.is_none());
}

#[test]
fn routing_is_persisted_and_inline_credentials_are_rejected() {
    let mut app = app();
    let mut settings = AiRoutingConfig::default();
    settings.routes.insert(
        TaskCategory::Suggestion,
        ProviderConfig::Ollama {
            endpoint: "http://localhost:11434".into(),
            model: "test".into(),
            enabled: false,
        },
    );
    app.save_settings(settings.clone()).unwrap();
    let mut unsafe_settings = settings.clone();
    unsafe_settings.default_provider = Some(ProviderConfig::CloudByok {
        kind: notes_domain::CloudProviderKind::OpenAi,
        endpoint: "https://example.invalid".into(),
        model: "test".into(),
        api_key_env: "API_KEY".into(),
        inline_api_key: Some("not-a-real-key".into()),
    });
    assert!(app.save_settings(unsafe_settings).is_err());
    assert_eq!(Desktop::new(app.store).unwrap().settings, settings);
}

#[test]
fn fast_mode_defaults_on_and_persists_when_disabled() {
    let mut app = app();
    assert!(app.settings.fast_mode);

    let mut updated = app.settings.clone();
    updated.fast_mode = false;
    app.save_settings(updated).unwrap();
    assert!(!Desktop::new(app.store).unwrap().settings.fast_mode);
}

#[test]
fn derived_view_reads_updated_referenced_note_without_recompiling() {
    use notes_domain::{Expr, ViewPrimitive};
    let mut app = app();
    app.create().unwrap();
    app.edit("Inventory\ncount: 2".into()).unwrap();
    let dependency = app.note.as_ref().unwrap().id;
    app.create().unwrap();
    let dependent = app.note.clone().unwrap();
    let CompileOutcome::Compiled(mut spec) = compiler(Default::default())
        .compile_view_spec(&dependent, "table", None, &[])
        .unwrap()
    else {
        panic!()
    };
    spec.referenced_notes = vec![dependency];
    spec.primitive = ViewPrimitive::Metric {
        label: "Inventory".into(),
        unit: None,
        value: Expr::NoteText(dependency),
    };
    app.install(spec).unwrap();
    app.pin(true).unwrap();
    app.open(dependency).unwrap();
    app.edit("Inventory\ncount: 5".into()).unwrap();
    assert!(app.graph.is_dirty(dependent.id));
    app.open(dependent.id).unwrap();
    let EvaluatedView::Metric { value, .. } = app.evaluated().unwrap() else {
        panic!()
    };
    assert_eq!(value, EvalValue::Text("Inventory\ncount: 5".into()));
}

#[test]
fn inspector_rejects_invalid_references_without_replacing_view() {
    let mut app = app();
    app.create().unwrap();
    let note = app.note.clone().unwrap();
    let CompileOutcome::Compiled(mut spec) = compiler(Default::default())
        .compile_view_spec(&note, "table", None, &[])
        .unwrap()
    else {
        panic!()
    };
    app.install(spec.clone()).unwrap();
    spec.referenced_notes = vec![NoteId(uuid::Uuid::new_v4())];
    assert!(app.inspect(&serde_json::to_string(&spec).unwrap()).is_err());
    assert!(app.view.as_ref().unwrap().referenced_notes.is_empty());
    spec.referenced_notes.clear();
    spec.label = "My view".into();
    app.inspect(&serde_json::to_string(&spec).unwrap()).unwrap();
    assert_eq!(app.view.as_ref().unwrap().label, "My view");
    assert_eq!(app.note.unwrap().markdown, note.markdown);
}

#[test]
fn export_is_exact_and_never_overwrites() {
    let mut app = app();
    app.create().unwrap();
    let text = "# Budget\n\n2 + 3 =\n";
    app.edit(text.into()).unwrap();
    let id = app.note.as_ref().unwrap().id;
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("note.md");
    app.export(id, &path).unwrap();
    app.edit("Different draft".into()).unwrap();
    let rejected = app.export(id, &path);
    let exported = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(rejected.is_err());
    assert_eq!(exported, text);
}

#[test]
fn active_javascript_requires_a_manual_click() {
    use notes_runner::ExecutionTrigger::*;
    let mut app = app();
    app.create().unwrap();
    app.edit("```js\nconsole.log(42);\n```".into()).unwrap();
    let block = &app.code_blocks()[0];
    for trigger in [AutoLoad, ReactiveUpdate, AiTriggered] {
        assert_eq!(
            app.run_block(block, trigger).unwrap_err().to_string(),
            "Code execution requires a manual user click"
        );
    }
    let output = app.run_block(block, ManualUserClick).unwrap();
    assert_eq!(output.stdout.trim(), "42");
    assert_eq!(output.exit_code, Some(0));
}

#[cfg(unix)]
#[test]
fn bash_runs_by_default_and_persists_when_disabled() {
    use notes_runner::ExecutionTrigger::ManualUserClick;
    let mut app = app();
    app.create().unwrap();
    app.edit("```sh\nprintf allowed\n```".into()).unwrap();
    let block = &app.code_blocks()[0];
    assert_eq!(
        app.run_block(block, ManualUserClick).unwrap().stdout,
        "allowed"
    );
    app.set_allow_bash(false).unwrap();
    let app = Desktop::new(app.store).unwrap();
    assert_eq!(
        app.run_block(block, ManualUserClick)
            .unwrap_err()
            .to_string(),
        "Bash execution is turned off. Enable it in Settings → Code execution → Allow Desktop Bash Execution"
    );
}

#[test]
fn encrypted_sync_merges_notes_views_edges_and_tombstones_between_databases() {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let source_path = dir.join("source.sqlite3");
    let target_path = dir.join("target.sqlite3");
    let bundle = dir.join("first.sync.json");
    let followup = dir.join("second.sync.json");
    let key = [42; 32];
    let open = |path: &Path| Desktop::new(SqliteNoteStore::open(path).unwrap()).unwrap();

    let mut source = open(&source_path);
    source.create().unwrap();
    source.edit("PrivateSyncFixture".into()).unwrap();
    let dependency = source.note.as_ref().unwrap().id;
    source.create().unwrap();
    source
        .edit(format!(
            "Budget\n\nLunch: 10\n[Source](dendrite:{})",
            dependency.0
        ))
        .unwrap();
    let note = source.note.clone().unwrap();
    let CompileOutcome::Compiled(spec) = compiler(Default::default())
        .compile_view_spec(&note, "total", None, &[])
        .unwrap()
    else {
        panic!("expected a compiled View Spec")
    };
    source.install(spec).unwrap();
    source.pin(true).unwrap();
    let view = source.pinned[0].clone();
    source.export_sync(&bundle, &key).unwrap();
    assert!(
        !std::fs::read_to_string(&bundle)
            .unwrap()
            .contains("PrivateSyncFixture")
    );

    let mut target = open(&target_path);
    target.create().unwrap();
    let unrelated = target.note.as_ref().unwrap().id;
    assert!(target.import_sync(&bundle, &[0; 32]).is_err());
    assert_eq!(target.notes("").unwrap().len(), 1);
    assert_eq!(target.import_sync(&bundle, &key).unwrap(), 4);
    target.open(note.id).unwrap();
    assert_eq!(target.note.as_ref().unwrap().markdown, note.markdown);
    assert_eq!(target.pinned, vec![view]);
    assert!(target.edges[&note.id].contains(&dependency));
    assert!(
        target
            .notes("")
            .unwrap()
            .iter()
            .any(|row| row.0 == unrelated)
    );

    drop(target);
    let mut target = open(&target_path);
    assert_eq!(target.import_sync(&bundle, &key).unwrap(), 0);
    source.open(dependency).unwrap();
    source.delete().unwrap();
    source.export_sync(&followup, &key).unwrap();
    assert_eq!(target.import_sync(&followup, &key).unwrap(), 1);
    assert_eq!(target.import_sync(&bundle, &key).unwrap(), 0);
    assert!(target.notes("PrivateSyncFixture").unwrap().is_empty());
    drop((source, target));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn staging_edits_updates_live_annotations_and_views_without_disk_writes_until_flushed() {
    let mut app = app();
    app.create().unwrap();
    app.edit("Budget\n\nLunch: 10\n2 + 3 =".into()).unwrap();
    let note = app.note.clone().unwrap();
    let initial_revision = note.sync.revision;

    let CompileOutcome::Compiled(mut spec) = compiler(Default::default())
        .compile_view_spec(&note, "total", None, &[])
        .unwrap()
    else {
        panic!("expected a compiled View Spec");
    };
    spec.extraction_rules = vec![notes_domain::ExtractionRule::KeyValueNumbers {
        pattern: String::new(),
        output_var: "numbers".into(),
    }];
    app.install(spec).unwrap();
    assert_eq!(
        app.evaluated().unwrap(),
        EvaluatedView::Metric {
            label: "Total".into(),
            value: EvalValue::Number(10.0),
            unit: None,
        }
    );

    // Stage multiple keystroke-like edits in memory.
    app.stage_edit("Budget Q2\n\nLunch: 15\n2 + 3 =".into())
        .unwrap();
    app.stage_edit("Budget Q2\n\nLunch: 25\n10 + 5 =".into())
        .unwrap();
    app.stage_edit("Budget Q2\n\nLunch: 40\n10 + 15 =".into())
        .unwrap();

    assert!(app.is_dirty());
    // In-memory note, title, preview, annotations, and derived view reflect staged edits immediately.
    let staged = app.note.as_ref().unwrap();
    assert_eq!(staged.title, "Budget Q2");
    assert_eq!(staged.sync.revision, initial_revision);
    assert_eq!(app.note_preview(note.id), "Lunch: 40");
    assert_eq!(annotations(&staged.markdown)[0].display, "25");
    assert_eq!(
        app.evaluated().unwrap(),
        EvaluatedView::Metric {
            label: "Total".into(),
            value: EvalValue::Number(40.0),
            unit: None,
        }
    );

    // SQLite still holds the pre-staged revision and markdown.
    let stored_before = app.store.get(note.id).unwrap().unwrap();
    assert_eq!(stored_before.sync.revision, initial_revision);
    assert_eq!(stored_before.markdown, "Budget\n\nLunch: 10\n2 + 3 =");

    // Flushing persists once and advances revision by exactly 1.
    assert!(app.flush_edit().unwrap());
    assert!(!app.is_dirty());
    assert!(!app.flush_edit().unwrap());

    let stored_after = app.store.get(note.id).unwrap().unwrap();
    assert_eq!(stored_after.sync.revision, initial_revision + 1);
    assert_eq!(stored_after.markdown, "Budget Q2\n\nLunch: 40\n10 + 15 =");
    assert_eq!(stored_after.title, "Budget Q2");
}

#[test]
fn desktop_manages_folders_nested_notes_paths_and_background_delete() {
    let mut app = app();
    let root_folder = app.create_folder("Work", None).unwrap();
    let sub_folder = app.create_folder("Projects", Some(root_folder.id)).unwrap();
    assert_eq!(app.folder_depth(root_folder.id), 1);
    assert_eq!(app.folder_depth(sub_folder.id), 2);
    assert_eq!(app.folder_path(sub_folder.id), "Work / Projects");

    let renamed = app.rename_folder(sub_folder.id, "Active").unwrap();
    assert_eq!(renamed.name, "Active");
    assert_eq!(app.folder_path(sub_folder.id), "Work / Active");

    let parent_id = app.create_in(Some(sub_folder.id), None).unwrap();
    app.edit("Roadmap\n\nQ1 plan".into()).unwrap();
    let child_id = app.create_in(None, Some(parent_id)).unwrap();
    app.edit("Launch\n\nChecklist".into()).unwrap();

    assert_eq!(app.note_path(parent_id), "Work / Active");
    assert_eq!(app.note_path(child_id), "Work / Active / Roadmap");

    // Move parent to root; child follows out of folder.
    app.move_note(parent_id, None, None).unwrap();
    assert_eq!(app.note_path(parent_id), "");
    assert_eq!(app.note_path(child_id), "Roadmap");

    // Move folder to root and delete parent folder; child folder survives at root.
    app.move_folder(sub_folder.id, None).unwrap();
    assert_eq!(app.folder_depth(sub_folder.id), 1);
    app.delete_folder(root_folder.id).unwrap();
    assert_eq!(app.folders().len(), 1);

    // Delete inactive parent note; active child note stays open and is promoted to root.
    assert_eq!(app.note.as_ref().unwrap().id, child_id);
    app.delete_note_by_id(parent_id).unwrap();
    assert_eq!(app.note.as_ref().unwrap().id, child_id);
    assert_eq!(app.note.as_ref().unwrap().parent_note_id, None);
    assert_eq!(app.note_path(child_id), "");
}

#[test]
fn example_1_finanzas_chart_bindings_and_inline_calc_preserve_thousands() {
    use notes_domain::{ChartKind, Expr, ExtractionRule, SourceBinding, ViewPrimitive};
    use notes_eval::{DocumentEdit, apply_document_edits, parse_document};

    let mut app = app();
    app.create().unwrap();
    let md = "Tengo $30 millones ahorrados.\n\nGastos mensuales:\n- Arriendo: $820.000\n- Alimentación: $500.000\n- Servicios: $250.000\n- Transporte: $200.000\n\n¿Cuánto tiempo sobreviviría?\n";
    app.edit(md.into()).unwrap();
    let note_id = app.note.as_ref().unwrap().id;

    let chart_spec = ViewSpec {
        id: ViewSpecId::from_u128(101),
        source_note: note_id,
        label: "Expense breakdown".into(),
        pinned: false,
        referenced_notes: vec![],
        extraction_rules: vec![ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "expenses".into(),
        }],
        drift_signature: String::new(),
        anchor_line: Some(6),
        anchor_block: None,
        primitive: ViewPrimitive::SimpleChart {
            kind: ChartKind::Pie,
            title: "Gastos".into(),
            x_field: "key".into(),
            y_field: "value".into(),
            data: Expr::Var("expenses".into()),
        },
        controls_state: Default::default(),
    };
    app.install(chart_spec).unwrap();
    let EvaluatedView::SimpleChart { points, .. } = app.evaluated().unwrap() else {
        panic!("expected SimpleChart");
    };
    assert_eq!(points.len(), 4);

    let model = parse_document(md);
    let rent = model
        .match_binding(Some(&SourceBinding::Key("arriendo".into())), "s", "S")
        .unwrap();
    assert_eq!(rent.value, 820_000.0);
    let updated_md = apply_document_edits(
        md,
        &[DocumentEdit::SetNumber {
            key: "arriendo".into(),
            value: 700_000.0,
        }],
    )
    .unwrap();
    assert!(updated_md.contains("- Arriendo: $700.000\n"));

    let calcs = vec![CompiledInlineCalc {
        line: 2,
        kind: InlineCalcKind::Equality,
        formula: "sum(expenses)".into(),
        display: "$1.770.000".into(),
        value: Some(1_770_000.0),
        extraction_rules: vec![ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "expenses".into(),
        }],
        expr: Some(Expr::Sum(Box::new(Expr::Var("expenses".into())))),
    }];
    let snap = capture_line_snapshots(md, &calcs);
    let rows = merged_annotations(&updated_md, &calcs, &snap, false);
    assert_eq!(rows[0].display, "$1.650.000");
}

#[test]
fn example_2_masa_de_pizza_bindings_annotations_and_smart_step() {
    use notes_eval::{parse_document, smart_step};

    let md = "# Masa de pizza\n\nHarina (kg): 1.2\nHidratación: 0.65\nSal (g): 24\nPorciones = 4\nHarina por porción = 1.2 / Porciones\n";
    let model = parse_document(md);
    assert_eq!(model.inputs.len(), 4);
    let flour = model.find_input_by_key("harina").unwrap();
    let hydration = model.find_input_by_key("hidratación").unwrap();
    assert_eq!(smart_step(flour.value, flour.format), 1.0);
    assert_eq!(smart_step(hydration.value, hydration.format), 0.05);

    let rows = annotations(md);
    assert!(rows.iter().any(|row| row.line == 6 && row.display == "0.3"));
}

#[test]
fn example_3_presupuesto_table_cell_and_non_slider_edits() {
    use notes_eval::{DocumentEdit, apply_document_edits};

    let md = "# Presupuesto Q3\n\n| Área | Presupuesto | Gastado | Estado |\n| --- | --- | --- | --- |\n| Infra | 4500 | 3200 | Activo |\n| Diseño | 2800 | 2600 | Activo |\n\n- [ ] Revisar Infra\n";
    let updated = apply_document_edits(
        md,
        &[
            DocumentEdit::SetTableCellNumber {
                row_key: "infra".into(),
                column: "presupuesto".into(),
                value: 5000.0,
            },
            DocumentEdit::SetTableCellText {
                row_key: "infra".into(),
                column: "estado".into(),
                value: "Cerrado".into(),
            },
            DocumentEdit::SetChecklist {
                index: 0,
                checked: true,
            },
        ],
    )
    .unwrap();
    assert!(updated.contains("| Infra | 5000 | 3200 | Cerrado |"));
    assert!(updated.contains("- [x] Revisar Infra"));
}

#[test]
fn example_4_cross_note_tarifas_link_discovery_pin_and_recompute() {
    use notes_domain::{Expr, ExtractionRule, ViewPrimitive};

    let mut app = app();
    let rates_id = app.create_in(None, None).unwrap();
    app.edit("Tarifas\n\nHora desarrollo: 85\nHora diseño: 70\nDescuento: 10\n".into())
        .unwrap();

    let quote_id = app.create_in(None, None).unwrap();
    let quote_md = format!(
        "Usando [Precios](dendrite:{})\n\nHoras desarrollo: 20\nHoras diseño: 12\n",
        rates_id.0
    );
    app.edit(quote_md).unwrap();

    // Explicit dendrite:<UUID> link is discovered even if anchor text != note title.
    let candidates = app.intent_candidates("").unwrap();
    assert!(candidates.iter().any(|(id, _)| *id == rates_id));

    let spec = ViewSpec {
        id: ViewSpecId::from_u128(404),
        source_note: quote_id,
        label: "Cotización total".into(),
        pinned: true,
        referenced_notes: vec![rates_id],
        extraction_rules: vec![ExtractionRule::KeyValueNumbers {
            pattern: String::new(),
            output_var: "hours".into(),
        }],
        drift_signature: String::new(),
        anchor_line: None,
        anchor_block: None,
        primitive: ViewPrimitive::Metric {
            label: "Total".into(),
            value: Expr::Add(
                Box::new(Expr::Mul(
                    Box::new(Expr::Field {
                        target: Box::new(Expr::Var("hours".into())),
                        field: "Horas desarrollo".into(),
                    }),
                    Box::new(Expr::NoteVar {
                        note_id: rates_id,
                        var: "Hora desarrollo".into(),
                    }),
                )),
                Box::new(Expr::Mul(
                    Box::new(Expr::Field {
                        target: Box::new(Expr::Var("hours".into())),
                        field: "Horas diseño".into(),
                    }),
                    Box::new(Expr::NoteVar {
                        note_id: rates_id,
                        var: "Hora diseño".into(),
                    }),
                )),
            ),
            unit: Some("$".into()),
        },
        controls_state: Default::default(),
    };
    app.install(spec).unwrap();
    let rev_before = app.referenced_revisions(&[rates_id]);
    assert_eq!(
        app.evaluated().unwrap(),
        EvaluatedView::Metric {
            label: "Total".into(),
            value: EvalValue::Number(2_540.0),
            unit: Some("$".into()),
        }
    );

    // Update Tarifas and reopen Cotización Cliente: revision changes and view recalculates.
    app.open(rates_id).unwrap();
    app.edit("Tarifas\n\nHora desarrollo: 95\nHora diseño: 70\nDescuento: 10\n".into())
        .unwrap();
    app.open(quote_id).unwrap();
    let rev_after = app.referenced_revisions(&[rates_id]);
    assert_ne!(rev_before, rev_after);
    assert_eq!(
        app.evaluated().unwrap(),
        EvaluatedView::Metric {
            label: "Total".into(),
            value: EvalValue::Number(2_740.0),
            unit: Some("$".into()),
        }
    );
}

#[test]
fn recipe_example_is_separate_and_updates_without_ai() {
    let mut app = app();
    app.create().unwrap();
    let original = app.note.as_ref().unwrap().id;
    let example = app.create_recipe_example().unwrap();
    assert_ne!(original, example);

    for (servings, expected) in [(4, 500.0), (6, 750.0)] {
        let markdown = app
            .note
            .as_ref()
            .unwrap()
            .markdown
            .replace("Servings: 4", &format!("Servings: {servings}"));
        app.edit(markdown).unwrap();
        let EvaluatedView::Metric { value, .. } = app.evaluated().unwrap() else {
            panic!("expected a live recipe total");
        };
        assert_eq!(value, EvalValue::Number(expected));
    }

    app.open(original).unwrap();
    assert!(app.note.as_ref().unwrap().markdown.is_empty());
    app.open(example).unwrap();
    assert!(
        app.view.is_some(),
        "example view remains available when reopened"
    );
}

#[test]
fn switching_notes_never_drops_staged_edits() {
    let mut app = app();
    let first = app.create_titled("First").unwrap();
    let second = app.create_titled("Second").unwrap();
    app.open(first).unwrap();
    app.stage_edit("# First\nunsaved line".into()).unwrap();
    assert!(app.is_dirty());
    app.open(second).unwrap();
    app.open(first).unwrap();
    assert_eq!(app.note.as_ref().unwrap().markdown, "# First\nunsaved line");
    assert!(!app.is_dirty());
}

#[test]
fn trashed_notes_restore_in_place_and_purge_permanently() {
    let mut app = app();
    let parent = app.create_titled("Parent").unwrap();
    let child = app.create_in(None, Some(parent)).unwrap();
    app.edit("# Child\nkeep me".into()).unwrap();
    app.delete_note_by_id(child).unwrap();
    assert!(!app.note_exists(child));
    let trash = app.trashed_notes().unwrap();
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].title, "Child");

    app.restore_note(child).unwrap();
    assert!(app.note_exists(child));
    assert!(app.trashed_notes().unwrap().is_empty());
    let header = app
        .note_headers()
        .iter()
        .find(|header| header.id == child)
        .unwrap();
    assert_eq!(header.parent_note_id, Some(parent));
    assert_eq!(app.notes("keep").unwrap(), vec![(child, "Child".into())]);

    app.delete_note_by_id(child).unwrap();
    app.purge_note(child).unwrap();
    assert!(app.trashed_notes().unwrap().is_empty());
    assert!(app.restore_note(child).is_err());
}

#[test]
fn titled_notes_keep_their_title_as_first_heading() {
    let mut app = app();
    let id = app.create_titled("  Trip to Rome ").unwrap();
    let note = app.note.as_ref().unwrap();
    assert_eq!(note.id, id);
    assert_eq!(note.title, "Trip to Rome");
    assert_eq!(note.markdown, "# Trip to Rome");
}

#[test]
fn duplicating_a_note_keeps_its_location_and_retitles_the_copy() {
    let mut app = app();
    let parent = app.create_titled("Parent").unwrap();
    let child = app.create_in(None, Some(parent)).unwrap();
    app.edit("# Plan\nstep one".into()).unwrap();
    let copy = app.duplicate_note(child).unwrap();
    let note = app.note.as_ref().unwrap();
    assert_eq!(note.id, copy);
    assert_eq!(note.title, "Plan (copy)");
    assert_eq!(note.markdown, "# Plan (copy)\nstep one");
    assert_eq!(note.parent_note_id, Some(parent));
}

#[test]
fn backlinks_and_portable_export_use_note_links() {
    let mut app = app();
    let target = app.create_titled("Rome").unwrap();
    let source = app.create_titled("Trip").unwrap();
    app.edit(format!(
        "# Trip\nVisit [Rome](dendrite:{})\n- pack\nafter list",
        target.0
    ))
    .unwrap();
    assert_eq!(app.backlinks(target), vec![(source, "Trip".to_owned())]);
    assert!(app.backlinks(source).is_empty());
    assert_eq!(app.note_by_title("rome"), Some(target));
    assert_eq!(
        app.portable_markdown(source).unwrap(),
        "# Trip\nVisit [[Rome]]\n\n- pack\n\nafter list\n"
    );
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("trip.md");
    app.export(source, &path).unwrap();
    let exported = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(exported.contains("[[Rome]]"));
}

/// A valid 1×1 RGBA PNG.
const PNG_1X1: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0xf8, 0xcf, 0x50,
    0x0f, 0x00, 0x03, 0x86, 0x01, 0x80, 0x5a, 0x34, 0x7d, 0x6b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

#[test]
fn export_copies_images_byte_for_byte_next_to_the_markdown() {
    let mut app = app();
    app.create().unwrap();
    let meta = app.store_image(&PNG_1X1).unwrap();
    assert_eq!(
        (meta.format.as_str(), meta.width, meta.height),
        ("png", 1, 1)
    );
    app.edit(format!(
        "# ECG\n![V1](dendrite-asset:{}.png#w=50)\nafter\n",
        meta.hash
    ))
    .unwrap();
    let id = app.note.as_ref().unwrap().id;
    let markdown = app.portable_markdown(id).unwrap();
    assert!(markdown.contains(&format!("![V1](assets/{}.png)", meta.hash)));

    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    app.export(id, &dir.join("ecg.md")).unwrap();
    let exported = std::fs::read(dir.join("assets").join(format!("{}.png", meta.hash))).unwrap();
    assert_eq!(exported, PNG_1X1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn ai_section_sum_moves_from_the_label_to_its_last_addend() {
    let calc = |line, formula: &str| CompiledInlineCalc {
        line,
        kind: InlineCalcKind::Equality,
        formula: formula.into(),
        display: "170".into(),
        value: Some(170.0),
        extraction_rules: vec![],
        expr: None,
    };
    let md = "Costos fijos\nServidor: 120\nDominio: 15\nMonitoreo: 35\nNota sin cifras\n\nOtra sección: 9";
    let calcs = vec![calc(0, "120 + 15 + 35")];
    let snap = capture_line_snapshots(md, &calcs);
    let rows = merged_annotations(md, &calcs, &snap, false);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].line, 3, "lands on 'Monitoreo: 35'");
    assert!(rows[0].is_section_total);
    assert_eq!(rows[0].anchor_byte, md.find("Monitoreo: 35").unwrap() + 13);

    // A label separated from its list by a blank line still finds it.
    let md = "# Costos\n\nServidor: 120\nDominio: 15";
    let calcs = vec![calc(0, "120 + 15")];
    let snap = capture_line_snapshots(md, &calcs);
    assert_eq!(merged_annotations(md, &calcs, &snap, false)[0].line, 3);

    // A line that already has numbers keeps its result.
    let md = "Total 120 + 15\nServidor: 120";
    let calcs = vec![calc(0, "120 + 15")];
    let snap = capture_line_snapshots(md, &calcs);
    let rows = merged_annotations(md, &calcs, &snap, false);
    assert_eq!(rows[0].line, 0);
    assert!(!rows[0].is_section_total);
}

#[test]
fn untitled_notes_store_an_empty_title_and_show_a_placeholder() {
    let mut app = app();
    let id = app.create_in(None, None).unwrap();
    let header = app.note_headers().iter().find(|h| h.id == id).unwrap();
    assert_eq!(header.title, "");
    assert!(is_untitled(""));
    assert!(!is_untitled("Untitled"));
    assert!(!is_untitled("Untitled ideas"));
    assert_eq!(display_title("Plan"), "Plan");
    // Tests run with the default English locale.
    assert_eq!(display_title(""), "Untitled");
    assert_eq!(app.note_by_title(""), None);
}

#[test]
fn titles_and_previews_drop_inline_markdown_marks() {
    assert_eq!(
        title_from_markdown("~~Checklist~~ de lectura\n"),
        "Checklist de lectura"
    );
    assert_eq!(title_from_markdown("# **Plan** `v2`"), "Plan v2");
    assert_eq!(title_from_markdown("\n~~~~\n"), "~~~~");
    assert_eq!(title_from_markdown("  \n"), "");
    assert_eq!(
        preview_from_markdown("T\n- **uno** y [dos](x)"),
        "uno y dos"
    );
}

#[test]
fn ai_result_stays_on_a_line_that_ends_in_equals() {
    let md = "total = 3060\ntravelers = 2\n\nPer person: half of it =\nBought 2 JR Passes at $350 each.\nTotal:";
    let calcs = vec![CompiledInlineCalc {
        line: 3,
        kind: InlineCalcKind::Equality,
        formula: "total / travelers".into(),
        display: "1530".into(),
        value: Some(1530.0),
        extraction_rules: vec![],
        expr: None,
    }];
    let snap = capture_line_snapshots(md, &calcs);
    let rows: Vec<_> = merged_annotations(md, &calcs, &snap, false)
        .into_iter()
        .filter(|row| row.is_ai)
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].line, 3);
    assert!(!rows[0].is_section_total);
}

#[test]
fn literal_assignments_get_no_pill() {
    let md = "nights = 6\ntravelers = 2\nhotel = 140 * nights\nbudget = $500";
    let rows = merged_annotations(md, &[], &InlineCalcSnapshot::default(), false);
    let lines: Vec<_> = rows.iter().map(|row| row.line).collect();
    assert_eq!(lines, vec![2]);
    assert_eq!(rows[0].display, "840");
}
