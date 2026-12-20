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
        document: None,
        folder_id: None,
        parent_note_id: None,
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
        anchor_line: None,
        anchor_block: None,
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
        anchor_line: None,
        anchor_block: None,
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
            origin_lines: vec![0, 1],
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

#[test]
fn folders_enforce_200_depth_limit_cycles_and_safe_reparenting() {
    use notes_domain::MAX_FOLDER_DEPTH;

    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    assert!(matches!(
        store.create_folder("   ", None),
        Err(StoreError::InvalidFolderName)
    ));

    // Create exactly MAX_FOLDER_DEPTH (200) nested folders.
    let mut parent = None;
    let mut chain = Vec::with_capacity(MAX_FOLDER_DEPTH);
    for level in 1..=MAX_FOLDER_DEPTH {
        let folder = store
            .create_folder(&format!("Level {level}"), parent)
            .unwrap();
        assert_eq!(folder.parent_id, parent);
        parent = Some(folder.id);
        chain.push(folder);
    }
    // Level 201 must fail.
    assert!(matches!(
        store.create_folder("Too deep", parent),
        Err(StoreError::MaxDepthExceeded { max }) if max == MAX_FOLDER_DEPTH
    ));

    // Self-move and ancestor->descendant move must fail with CycleDetected.
    assert!(matches!(
        store.move_folder(chain[0].id, Some(chain[0].id)),
        Err(StoreError::CycleDetected)
    ));
    assert!(matches!(
        store.move_folder(chain[0].id, Some(chain[5].id)),
        Err(StoreError::CycleDetected)
    ));

    // Moving a 2-level subtree onto level 199 would reach depth 201 -> rejected.
    let extra_parent = store.create_folder("Extra Root", None).unwrap();
    let extra_child = store
        .create_folder("Extra Child", Some(extra_parent.id))
        .unwrap();
    assert!(matches!(
        store.move_folder(extra_parent.id, Some(chain[MAX_FOLDER_DEPTH - 2].id)),
        Err(StoreError::MaxDepthExceeded { max }) if max == MAX_FOLDER_DEPTH
    ));

    // Moving extra_parent under level 198 produces exact depth 200 -> allowed.
    let moved = store
        .move_folder(extra_parent.id, Some(chain[MAX_FOLDER_DEPTH - 3].id))
        .unwrap();
    assert_eq!(moved.parent_id, Some(chain[MAX_FOLDER_DEPTH - 3].id));

    // Rename & delete reparents child folder and contained notes to deleted folder's parent.
    let renamed = store
        .rename_folder(extra_child.id, "Renamed Child")
        .unwrap();
    assert_eq!(renamed.name, "Renamed Child");
    let note = store
        .create_note_in("Inside", "body", Some(extra_parent.id), None)
        .unwrap();
    assert_eq!(note.folder_id, Some(extra_parent.id));
    store.delete_folder(extra_parent.id).unwrap();
    let updated_child = store
        .list_folders()
        .unwrap()
        .into_iter()
        .find(|f| f.id == extra_child.id)
        .unwrap();
    assert_eq!(
        updated_child.parent_id,
        Some(chain[MAX_FOLDER_DEPTH - 3].id)
    );
    let updated_note = store.get(note.id).unwrap().unwrap();
    assert_eq!(updated_note.folder_id, Some(chain[MAX_FOLDER_DEPTH - 3].id));
}

#[test]
fn note_hierarchy_supports_200_levels_folder_propagation_and_delete_promotion() {
    use notes_domain::MAX_NOTE_HIERARCHY_DEPTH;

    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let folder_a = store.create_folder("Alpha", None).unwrap();
    let folder_b = store.create_folder("Beta", None).unwrap();

    let root = store
        .create_note_in("Root", "root", Some(folder_a.id), None)
        .unwrap();
    let child = store
        .create_note_in("Child", "child", None, Some(root.id))
        .unwrap();
    let grandchild = store
        .create_note_in("Grandchild", "grandchild", None, Some(child.id))
        .unwrap();
    assert_eq!(child.folder_id, Some(folder_a.id));
    assert_eq!(grandchild.folder_id, Some(folder_a.id));

    // Moving root to folder_b propagates folder_id to all descendants.
    let moved_root = store.move_note(root.id, Some(folder_b.id), None).unwrap();
    assert_eq!(moved_root.folder_id, Some(folder_b.id));
    assert_eq!(
        store.get(child.id).unwrap().unwrap().folder_id,
        Some(folder_b.id)
    );
    assert_eq!(
        store.get(grandchild.id).unwrap().unwrap().folder_id,
        Some(folder_b.id)
    );

    // Editing text via upsert_note preserves folder_id and parent_note_id.
    let mut edited = store.get(child.id).unwrap().unwrap();
    edited.markdown = "updated child".into();
    let saved = store.upsert_note(&edited).unwrap();
    assert_eq!(saved.folder_id, Some(folder_b.id));
    assert_eq!(saved.parent_note_id, Some(root.id));

    // Cycle rejection.
    assert!(matches!(
        store.move_note(root.id, None, Some(root.id)),
        Err(StoreError::CycleDetected)
    ));
    assert!(matches!(
        store.move_note(root.id, None, Some(grandchild.id)),
        Err(StoreError::CycleDetected)
    ));

    // Deleting middle note promotes grandchild to root.
    store.soft_delete_note(child.id).unwrap();
    let promoted = store.get(grandchild.id).unwrap().unwrap();
    assert_eq!(promoted.parent_note_id, Some(root.id));

    // Exact 200-level note chain succeeds; 201 fails.
    let mut parent = None;
    for level in 1..=MAX_NOTE_HIERARCHY_DEPTH {
        let n = store
            .create_note_in(&format!("N{level}"), "", None, parent)
            .unwrap();
        parent = Some(n.id);
    }
    assert!(matches!(
        store.create_note_in("Overflow", "", None, parent),
        Err(StoreError::MaxDepthExceeded { max }) if max == MAX_NOTE_HIERARCHY_DEPTH
    ));
}

#[test]
fn migrates_v1_database_to_v2_preserving_notes_and_adding_hierarchy_columns() {
    let scratch = Scratch::new();
    let path = scratch.0.join("v1-to-v2.sqlite");
    let id = NoteId::from_u128(0x11111111_2222_4333_8444_555555555555);
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE notes (
                id TEXT PRIMARY KEY NOT NULL,
                title TEXT NOT NULL,
                markdown TEXT NOT NULL,
                revision INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                modified_at_ms INTEGER NOT NULL,
                deleted INTEGER NOT NULL,
                fts_id INTEGER NOT NULL UNIQUE
            );
            CREATE TABLE pinned_views (
                id TEXT PRIMARY KEY NOT NULL,
                source_note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
                label TEXT NOT NULL,
                spec_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                modified_at_ms INTEGER NOT NULL
            );
            CREATE TABLE note_edges (
                dependent_id TEXT NOT NULL REFERENCES notes(id),
                dependency_id TEXT NOT NULL REFERENCES notes(id),
                PRIMARY KEY (dependent_id, dependency_id)
            );
            CREATE TABLE app_settings (
                key TEXT PRIMARY KEY NOT NULL,
                value_json TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE notes_fts USING fts5(title, markdown);
            CREATE TRIGGER notes_insert AFTER INSERT ON notes WHEN new.deleted = 0 BEGIN
                INSERT INTO notes_fts(rowid, title, markdown) VALUES (new.fts_id, new.title, new.markdown);
            END;
            CREATE TRIGGER notes_delete AFTER DELETE ON notes WHEN old.deleted = 0 BEGIN
                DELETE FROM notes_fts WHERE rowid = old.fts_id;
            END;
            CREATE TRIGGER notes_update AFTER UPDATE OF title, markdown, deleted ON notes
            WHEN old.title <> new.title OR old.markdown <> new.markdown OR old.deleted <> new.deleted BEGIN
                DELETE FROM notes_fts WHERE rowid = old.fts_id AND old.deleted = 0;
                INSERT INTO notes_fts(rowid, title, markdown)
                    SELECT new.fts_id, new.title, new.markdown WHERE new.deleted = 0;
            END;
            PRAGMA user_version = 1;",
        )
        .unwrap();
        db.execute(
            "INSERT INTO notes (id, title, markdown, revision, created_at_ms, modified_at_ms, deleted, fts_id)
             VALUES (?1, 'Legacy V1', '# Legacy V1\n\nBody', 3, 100, 200, 0, 1)",
            [id.0.to_string()],
        )
        .unwrap();
    }

    let mut store = SqliteNoteStore::open(&path).unwrap();
    let note = store.get(id).unwrap().unwrap();
    assert_eq!(note.title, "Legacy V1");
    assert_eq!(note.folder_id, None);
    assert_eq!(note.parent_note_id, None);
    let folder = store.create_folder("Migrated", None).unwrap();
    let moved = store.move_note(id, Some(folder.id), None).unwrap();
    assert_eq!(moved.folder_id, Some(folder.id));
    assert_eq!(store.list_folders().unwrap(), vec![folder]);
}

#[test]
fn persists_block_document_marks_colors_and_pinned_views_while_stripping_ephemeral_views() {
    use notes_domain::{BlockDocument, MarkAction, TextColor};

    let scratch = Scratch::new();
    let path = scratch.0.join("blocks.sqlite");
    let pinned_view_id = ViewSpecId::from_u128(77);
    let ephemeral_view_id = ViewSpecId::from_u128(88);

    let note_id = {
        let mut store = SqliteNoteStore::open(&path).unwrap();
        let mut note = store.create_note("Pizza", "# Pizza\nServings: 4").unwrap();
        let mut doc = BlockDocument::from_markdown("# Pizza\nServings: 4");
        let servings_id = doc.blocks[1].id;
        doc.apply_mark(servings_id, 0..8, MarkAction::ToggleUnderline);
        doc.set_blocks_color(&[servings_id], Some(TextColor::Purple));
        doc.upsert_view_block(pinned_view_id, false, Some(servings_id));
        doc.upsert_view_block(ephemeral_view_id, true, None);
        note.set_document(doc);
        store.upsert_note(&note).unwrap();
        note.id
    };

    let store = SqliteNoteStore::open(&path).unwrap();
    let reopened = store.get(note_id).unwrap().unwrap();
    let doc = reopened.document.expect("block document should persist");
    assert_eq!(doc.blocks.len(), 3);
    assert_eq!(doc.blocks[1].color, Some(TextColor::Purple));
    assert!(doc.blocks[1].runs().unwrap()[0].marks.underline);
    assert!(doc.view_block_id(pinned_view_id).is_some());
    assert!(doc.view_block_id(ephemeral_view_id).is_none());
    assert_eq!(store.search("Servings").unwrap(), vec![note_id]);
}

#[test]
fn trash_restores_notes_in_place_and_purge_erases_content() {
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let folder = store.create_folder("Projects", None).unwrap();
    let parent = store
        .create_note_in("Parent", "# Parent", Some(folder.id), None)
        .unwrap();
    let child = store
        .create_note_in(
            "Child",
            "# Child\nsecret plan",
            Some(folder.id),
            Some(parent.id),
        )
        .unwrap();
    let grandchild = store
        .create_note_in("Grandchild", "deep", Some(folder.id), Some(child.id))
        .unwrap();

    store.soft_delete_note(child.id).unwrap();
    let trashed = store.list_trashed_notes().unwrap();
    assert_eq!(trashed.len(), 1);
    assert_eq!(trashed[0].id, child.id);
    assert!(store.search_notes("secret", 10).unwrap().is_empty());
    // Live children are promoted, the trashed note keeps its original location.
    assert_eq!(
        store.get(grandchild.id).unwrap().unwrap().parent_note_id,
        Some(parent.id)
    );

    let restored = store.restore_note(child.id).unwrap();
    assert!(!restored.sync.deleted);
    assert_eq!(restored.folder_id, Some(folder.id));
    assert_eq!(restored.parent_note_id, Some(parent.id));
    assert_eq!(restored.markdown, "# Child\nsecret plan");
    assert_eq!(store.search("secret").unwrap(), vec![child.id]);
    assert!(store.list_trashed_notes().unwrap().is_empty());
    assert!(matches!(
        store.restore_note(child.id),
        Err(StoreError::NoteNotFound(_))
    ));

    // A missing parent falls back to the root of the original folder.
    store.soft_delete_note(child.id).unwrap();
    store.soft_delete_note(parent.id).unwrap();
    let orphan = store.restore_note(child.id).unwrap();
    assert_eq!(orphan.parent_note_id, None);
    assert_eq!(orphan.folder_id, Some(folder.id));

    store.purge_note(parent.id).unwrap();
    assert!(store.list_trashed_notes().unwrap().is_empty());
    let tombstone = store.get_note(parent.id).unwrap().unwrap();
    assert!(tombstone.sync.deleted);
    assert!(tombstone.markdown.is_empty());
    assert!(matches!(
        store.restore_note(parent.id),
        Err(StoreError::NoteNotFound(_))
    ));
    assert!(matches!(
        store.purge_note(child.id),
        Err(StoreError::NoteNotFound(_))
    ));
}

#[test]
fn context_facts_and_notifications_round_trip() {
    use notes_storage::StoredFacts;
    let dir = std::env::temp_dir().join(format!("dendrite-context-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ctx.sqlite3");
    let _ = std::fs::remove_file(&path);
    let mut store = SqliteNoteStore::open(&path).unwrap();
    let fact = |json: &str, at| StoredFacts {
        entity_key: "gh-pr:a/b#1".into(),
        provider: "github_pr".into(),
        facts_json: json.into(),
        fetched_at_ms: at,
    };
    store.save_entity_facts(&[fact("{}", 1)]).unwrap();
    store.save_entity_facts(&[fact("{\"x\":1}", 2)]).unwrap();
    let loaded = store
        .load_entity_facts(&["gh-pr:a/b#1".into(), "gh-pr:a/b#2".into()])
        .unwrap();
    assert_eq!(loaded, [fact("{\"x\":1}", 2)]);

    store.save_notification("a", "{\"v\":1}", 1).unwrap();
    store.save_notification("b", "{\"v\":2}", 3).unwrap();
    store.save_notification("a", "{\"v\":3}", 5).unwrap();
    assert_eq!(
        store.list_notifications(10).unwrap(),
        ["{\"v\":3}", "{\"v\":2}"]
    );
    drop(store);
    // Reopening an existing database keeps the tables (idempotent schema).
    let store = SqliteNoteStore::open(&path).unwrap();
    assert_eq!(store.list_notifications(1).unwrap(), ["{\"v\":3}"]);
    let _ = std::fs::remove_dir_all(&dir);
}
