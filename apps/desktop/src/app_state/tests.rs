use super::*;
use notes_ai::CompileOutcome;
use notes_domain::TaskCategory;

fn app() -> Desktop {
    Desktop::new(SqliteNoteStore::open(":memory:").unwrap()).unwrap()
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
fn links_invalidate_dependents_and_cycles_are_reported() {
    let mut app = app();
    app.create().unwrap();
    let a = app.note.as_ref().unwrap().id;
    app.create().unwrap();
    let b = app.note.as_ref().unwrap().id;
    app.edit(format!("[A](dendrite:{})", a.0)).unwrap();
    app.open(a).unwrap();
    app.edit(format!("[B](dendrite:{})", b.0)).unwrap();
    assert!(app.graph.is_dirty(b));
    assert!(!app.cycles.is_empty());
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
