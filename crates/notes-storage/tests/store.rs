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
    store.save_pinned_view(id, &view).unwrap();
    assert_eq!(store.pinned_views(id).unwrap(), vec![view]);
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
