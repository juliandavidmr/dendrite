use notes_domain::{Expr, Note, NoteId, SyncMeta, ViewPrimitive, ViewSpec, ViewSpecId};
use notes_storage::{NoteStore, SqliteNoteStore, StoreError};

#[test]
fn saves_searches_and_exports_source_separately_from_pinned_views() {
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let id = NoteId::from_u128(1);
    let mut note = Note {
        id,
        title: String::new(),
        markdown: "# Notebook\n\n2 + 3 =\n".into(),
        sync: SyncMeta {
            revision: 1,
            modified_at_ms: 1,
            created_at_ms: 0,
            deleted: false,
        },
    };
    store.save(&note).unwrap();
    assert_eq!(store.search("Note*").unwrap(), vec![id]);
    let view = ViewSpec {
        id: ViewSpecId::from_u128(2),
        source_note: id,
        label: "Total".into(),
        pinned: true,
        referenced_notes: vec![NoteId::from_u128(3)],
        extraction_rules: vec![],
        drift_signature: "number-lines".into(),
        controls_state: Default::default(),
        primitive: ViewPrimitive::Metric {
            label: "Total".into(),
            value: Expr::Add(Box::new(Expr::Number(2.0)), Box::new(Expr::Number(3.0))),
            unit: None,
        },
    };
    store.save_pinned_view(&view).unwrap();
    assert_eq!(store.list_pinned_views(id).unwrap(), vec![view]);
    assert_eq!(store.markdown(id).unwrap().unwrap(), note.markdown);
    assert_eq!(store.get(id).unwrap().unwrap(), note);

    note.markdown = "Revised source".into();
    assert!(matches!(store.save(&note), Err(StoreError::StaleRevision)));
    assert_eq!(store.search("Note*").unwrap(), vec![id]);
    note.sync.revision += 1;
    store.save(&note).unwrap();
    assert!(store.search("Notebook").unwrap().is_empty());
    assert_eq!(store.search("\"revised source\"").unwrap(), vec![id]);
}

#[test]
fn edits_and_deletes_keep_sync_metadata_and_search_in_step() {
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let mut first = store
        .create_note("Orchard planning", "# Spring\n\nRipe apples.")
        .unwrap();
    let second = store.create_note("Summer", "Ripe pears.").unwrap();
    assert_ne!(first.id, second.id);
    assert!(first.sync.created_at_ms > 0);
    assert_eq!(first.sync.modified_at_ms, first.sync.created_at_ms);
    assert_eq!(
        store.list_notes().unwrap(),
        vec![second.clone(), first.clone()]
    );
    for query in [
        "orch*",
        "\"ripe apples\"",
        "@orchard",
        "apples + - ( ) : { }",
    ] {
        let hits = store.search_notes(query, 10).unwrap();
        assert_eq!(hits.len(), 1, "{query:?}");
        assert_eq!(hits[0].id, first.id);
        assert!(!hits[0].snippet.is_empty());
    }
    assert!(store.search_notes("\" * : +", 10).unwrap().is_empty());
    assert!(store.search_notes("ripe", 0).unwrap().is_empty());
    assert_eq!(
        store.find_note_candidates("@orch", 1).unwrap()[0].id,
        first.id
    );
    assert_eq!(
        store
            .find_note_candidates("where are the pears", 1)
            .unwrap()[0]
            .id,
        second.id
    );

    let old = first.clone();
    first.title = "Harvest".into();
    first.markdown = "Ripe peaches.".into();
    let updated = store.upsert_note(&first).unwrap();
    assert_eq!(updated.sync.revision, old.sync.revision + 1);
    assert_eq!(updated.sync.created_at_ms, old.sync.created_at_ms);
    assert!(updated.sync.modified_at_ms > old.sync.modified_at_ms);
    assert_eq!(store.get_note(first.id).unwrap(), Some(updated.clone()));
    assert_eq!(store.list_notes().unwrap()[0], updated);
    assert!(store.search_notes("orchard", 10).unwrap().is_empty());

    store.soft_delete_note(first.id).unwrap();
    let tombstone = store.get_note(first.id).unwrap().unwrap();
    assert!(tombstone.sync.deleted);
    assert_eq!(tombstone.sync.revision, updated.sync.revision + 1);
    assert!(tombstone.sync.modified_at_ms > updated.sync.modified_at_ms);
    store.soft_delete_note(first.id).unwrap();
    assert_eq!(store.get_note(first.id).unwrap(), Some(tombstone));
    assert!(matches!(
        store.upsert_note(&first),
        Err(StoreError::StaleRevision)
    ));
    assert!(store.search_notes("peaches", 10).unwrap().is_empty());
    assert_eq!(store.list_notes().unwrap(), vec![second]);
}

struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "notes-storage-tests-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{error}"),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample_view(source_note: NoteId) -> ViewSpec {
    ViewSpec {
        id: ViewSpecId::from_u128(19),
        source_note,
        label: "Original view".into(),
        pinned: true,
        referenced_notes: vec![],
        extraction_rules: vec![],
        drift_signature: String::new(),
        controls_state: Default::default(),
        primitive: ViewPrimitive::Metric {
            label: "Total".into(),
            value: Expr::Number(2.0),
            unit: None,
        },
    }
}

#[test]
fn migrates_phase_zero_and_reopens_without_changing_note_identity() {
    let scratch = Scratch::new();
    let path = scratch.0.join("phase0.sqlite");
    let id = NoteId::from_u128(0xdeadbeef_1111_4222_8333_123456789abc);
    let view = sample_view(id);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!("phase0.sql")).unwrap();
    db.execute(
        "INSERT INTO notes (id, markdown, revision, modified_at_ms) VALUES (?1, '# Phase zero', 7, 123)",
        [id.0.as_bytes()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pinned_views (note_id, spec) VALUES (?1, ?2)",
        rusqlite::params![id.0.as_bytes(), serde_json::to_string(&view).unwrap()],
    )
    .unwrap();
    drop(db);

    for _ in 0..2 {
        let store = SqliteNoteStore::open(&path).unwrap();
        let note = store.get_note(id).unwrap().unwrap();
        assert_eq!(note.markdown, "# Phase zero");
        assert_eq!(note.sync.revision, 7);
        assert_eq!(note.sync.created_at_ms, 123);
        assert_eq!(note.sync.modified_at_ms, 123);
        assert_eq!(store.first_note_id().unwrap(), Some(id));
        assert_eq!(store.search_notes("phase", 10).unwrap()[0].id, id);
        assert_eq!(store.list_pinned_views(id).unwrap(), vec![view.clone()]);
    }
}

#[test]
fn malformed_legacy_view_rolls_back_the_migration() {
    let scratch = Scratch::new();
    let path = scratch.0.join("phase0.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!("phase0.sql")).unwrap();
    db.execute_batch(
        "INSERT INTO notes (id, markdown, revision, modified_at_ms)
             VALUES (zeroblob(16), 'Original markdown', 1, 42);
         INSERT INTO pinned_views (note_id, spec) VALUES (zeroblob(16), 'invalid');",
    )
    .unwrap();
    assert!(matches!(
        SqliteNoteStore::open(&path),
        Err(StoreError::Json(_))
    ));
    let spec: String = db
        .query_row("SELECT spec FROM pinned_views", [], |row| row.get(0))
        .unwrap();
    let markdown: String = db
        .query_row(
            "SELECT markdown FROM notes_fts WHERE notes_fts MATCH 'markdown'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(spec, "invalid");
    assert_eq!(markdown, "Original markdown");
}

#[test]
fn replaces_edges_and_restores_views_settings_and_search_from_backup() {
    use notes_domain::{AiRoutingConfig, DependencyEdge};
    let scratch = Scratch::new();
    let backup = scratch.0.join("backup.sqlite");
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let first = store.create_note("Budget", "budget records").unwrap();
    let second = store.create_note("Tasks", "more records").unwrap();
    let third = store.create_note("Activity", "activity log").unwrap();
    let mut view = sample_view(first.id);
    store.save_pinned_view(&view).unwrap();
    view.label = "Updated view".into();
    store.save_pinned_view(&view).unwrap();
    store
        .replace_note_edges(first.id, &[second.id, third.id])
        .unwrap();
    store
        .replace_note_edges(first.id, &[third.id, third.id])
        .unwrap();
    let edges = vec![DependencyEdge {
        dependent: first.id,
        dependency: third.id,
    }];
    assert_eq!(store.load_all_edges().unwrap(), edges);
    assert!(
        store
            .replace_note_edges(first.id, &[NoteId::from_u128(0)])
            .is_err()
    );
    assert_eq!(store.load_all_edges().unwrap(), edges);

    let routing = serde_json::to_string(&AiRoutingConfig::default()).unwrap();
    store.save_setting("ai-routing", "{}").unwrap();
    store.save_setting("ai-routing", &routing).unwrap();
    assert!(store.save_setting("ai-routing", "invalid").is_err());
    assert_eq!(
        store.get_setting("ai-routing").unwrap(),
        Some(routing.clone())
    );
    assert_eq!(store.get_setting("unset").unwrap(), None);

    store.backup_database(&backup).unwrap();
    store.soft_delete_note(first.id).unwrap();
    assert!(
        matches!(store.backup_database(&backup), Err(StoreError::Io(error))
        if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    let mut restored = SqliteNoteStore::open(&backup).unwrap();
    assert_eq!(restored.get_note(first.id).unwrap(), Some(first.clone()));
    assert_eq!(
        restored.list_pinned_views(first.id).unwrap(),
        vec![view.clone()]
    );
    assert_eq!(restored.search_notes("budget", 1).unwrap()[0].id, first.id);
    assert_eq!(restored.get_setting("ai-routing").unwrap(), Some(routing));
    assert_eq!(restored.load_all_edges().unwrap(), edges);
    restored.delete_pinned_view(view.id).unwrap();
    assert!(restored.list_pinned_views(first.id).unwrap().is_empty());
    restored.replace_note_edges(first.id, &[]).unwrap();
    assert!(restored.load_all_edges().unwrap().is_empty());
}

#[test]
fn markdown_files_preserve_source_and_never_clobber_without_permission() {
    use std::fs;
    let scratch = Scratch::new();
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let body = "# Résumé\r\n\r\n- 2 + 3\r\n";
    let first = store.create_note("../CON", body).unwrap();
    let second = store.create_note("CON", "another source").unwrap();
    let deleted = store.create_note("Deleted", "do not export").unwrap();
    store.soft_delete_note(deleted.id).unwrap();

    let single = scratch.0.join("single.md");
    fs::write(&single, "must survive").unwrap();
    assert!(
        matches!(store.export_note_markdown(first.id, &single, false),
        Err(StoreError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read_to_string(&single).unwrap(), "must survive");
    store.export_note_markdown(first.id, &single, true).unwrap();
    assert_eq!(fs::read_to_string(&single).unwrap(), body);
    assert!(matches!(
        store.export_note_markdown(deleted.id, &single, true),
        Err(StoreError::NoteNotFound(_))
    ));
    let imported = store.import_markdown_file(&single).unwrap();
    assert_eq!(imported.title, "single");
    assert_ne!(imported.id, first.id);
    assert_eq!(imported.markdown, body);

    let dir = scratch.0.join("export");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("note-CON.md"), "existing").unwrap();
    let paths = store.export_all_markdown(&dir).unwrap();
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().all(|p| p.parent() == Some(dir.as_path())));
    assert_eq!(
        fs::read_to_string(dir.join("note-CON.md")).unwrap(),
        "existing"
    );
    let mut output: Vec<_> = paths
        .iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect();
    output.sort();
    assert_eq!(output, vec![body, body, second.markdown.as_str()]);
    assert!(dir.join("note-CON-2.md").is_file());
    assert!(dir.join("note-CON-3.md").is_file());
}

#[test]
fn fts_prefers_title_hits_and_survives_vacuum_after_a_delete() {
    let scratch = Scratch::new();
    let path = scratch.0.join("notes.sqlite");
    let mut store = SqliteNoteStore::open(&path).unwrap();
    let deleted = store.create_note("Secret", "map").unwrap();
    let body = store.create_note("One", "map").unwrap();
    let title = store.create_note("Map", "two").unwrap();
    store.soft_delete_note(deleted.id).unwrap();
    drop(store);

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "DELETE FROM notes WHERE id = ?1",
        [deleted.id.0.to_string()],
    )
    .unwrap();
    db.execute_batch("VACUUM").unwrap();
    drop(db);

    let store = SqliteNoteStore::open(&path).unwrap();
    let hits = store.search_notes("map", 5).unwrap();
    assert_eq!(
        hits.iter().map(|hit| hit.id).collect::<Vec<_>>(),
        vec![title.id, body.id]
    );
    assert!(hits[0].score < hits[1].score);
    assert_eq!(store.find_note_candidates("M", 1).unwrap()[0].id, title.id);
    assert!(!store.find_note_candidates("@", 5).unwrap().is_empty());
    for query in ["NEAR(map ONE)", "*", "title:map", "\0map", "map \""] {
        assert!(store.search_notes(query, 5).is_ok(), "{query:?}");
    }
}

#[test]
fn ai_cache_persists_across_reopen_invalidates_on_edit_and_keeps_markdown_export_clean() {
    use notes_domain::{
        CompiledInlineCalc, ExtractionRule, InlineCalcKind, ProactiveAnalysis, Suggestion,
    };

    let scratch = Scratch::new();
    let path = scratch.0.join("ai-cache.sqlite");
    let markdown = "Coffee: 30\nTaxi: 40\nTrip subtotal:";

    let mut store = SqliteNoteStore::open(&path).unwrap();
    let note = store.create_note("Trip", markdown).unwrap();
    assert_eq!(store.load_ai_cache(note.id, markdown).unwrap(), None);

    let analysis = ProactiveAnalysis {
        inline_calcs: vec![
            CompiledInlineCalc {
                line: 2,
                kind: InlineCalcKind::Projection,
                formula: "Sum of all items".into(),
                display: "$70 USD".into(),
                value: Some(70.0),
                extraction_rules: vec![ExtractionRule::KeyValueNumbers {
                    pattern: String::new(),
                    output_var: "items".into(),
                }],
                expr: Some(Expr::Sum(Box::new(Expr::Var("items".into())))),
            },
            CompiledInlineCalc {
                line: 0,
                kind: InlineCalcKind::Notice,
                formula: "Daily caffeine budget".into(),
                display: "Within budget".into(),
                value: None,
                extraction_rules: vec![],
                expr: None,
            },
        ],
        suggestions: vec![Suggestion {
            id: "trip-summary".into(),
            label: "Trip Summary".into(),
            description: "Track expenses".into(),
            source_selection: Some(0..10),
            view: sample_view(note.id),
        }],
    };
    store.save_ai_cache(note.id, markdown, &analysis).unwrap();
    drop(store);

    // Reopen file-backed SQLite DB and verify exact round-trip.
    let reopened = SqliteNoteStore::open(&path).unwrap();
    assert_eq!(
        reopened.load_ai_cache(note.id, markdown).unwrap(),
        Some(analysis.clone())
    );

    // Changing markdown invalidates the cached result.
    assert_eq!(
        reopened
            .load_ai_cache(note.id, "Coffee: 35\nTaxi: 40\nTrip subtotal:")
            .unwrap(),
        None
    );

    // Markdown exports remain 100% pure source Markdown untouched by AI cache.
    let single = scratch.0.join("trip.md");
    reopened
        .export_note_markdown(note.id, &single, true)
        .unwrap();
    assert_eq!(std::fs::read_to_string(&single).unwrap(), markdown);
    let export_dir = scratch.0.join("exports");
    let exported = reopened.export_all_markdown(&export_dir).unwrap();
    assert_eq!(exported.len(), 1);
    assert_eq!(std::fs::read_to_string(&exported[0]).unwrap(), markdown);

    // Corrupt JSON returns Ok(None) cleanly without crashing.
    drop(reopened);
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "UPDATE note_ai_cache SET analysis_json = 'not valid json' WHERE note_id = ?1",
            [note.id.0.to_string()],
        )
        .unwrap();
    }
    let mut reopened = SqliteNoteStore::open(&path).unwrap();
    assert_eq!(reopened.load_ai_cache(note.id, markdown).unwrap(), None);

    // Re-save, then soft delete clears the cache.
    reopened
        .save_ai_cache(note.id, markdown, &analysis)
        .unwrap();
    assert_eq!(
        reopened.load_ai_cache(note.id, markdown).unwrap(),
        Some(analysis)
    );
    reopened.soft_delete_note(note.id).unwrap();
    assert_eq!(reopened.load_ai_cache(note.id, markdown).unwrap(), None);
}

#[test]
fn migrates_existing_v1_database_without_note_ai_cache_table() {
    use notes_domain::ProactiveAnalysis;

    let scratch = Scratch::new();
    let path = scratch.0.join("v1-legacy.sqlite");
    let mut store = SqliteNoteStore::open(&path).unwrap();
    let note = store.create_note("Existing", "Hello world").unwrap();
    drop(store);

    // Simulate an older v1 DB created before note_ai_cache existed.
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("DROP TABLE note_ai_cache;").unwrap();
    }

    let mut migrated = SqliteNoteStore::open(&path).unwrap();
    assert_eq!(
        migrated.load_ai_cache(note.id, "Hello world").unwrap(),
        None
    );
    let empty = ProactiveAnalysis::default();
    migrated
        .save_ai_cache(note.id, "Hello world", &empty)
        .unwrap();
    assert_eq!(
        migrated.load_ai_cache(note.id, "Hello world").unwrap(),
        Some(empty)
    );
}
