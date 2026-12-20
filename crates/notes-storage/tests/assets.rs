use notes_storage::{SqliteNoteStore, StoreError, asset_hash, sniff_image};

/// A PNG header (signature + IHDR for a 3×2 image) followed by arbitrary payload bytes.
fn png(payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&3u32.to_be_bytes());
    bytes.extend_from_slice(&2u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend_from_slice(payload);
    bytes
}

#[test]
fn stores_images_byte_for_byte_and_deduplicates_by_hash() {
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let original = png(&[1, 2, 3, 250, 0, 7]);
    let meta = store.put_asset(&original).unwrap();
    assert_eq!(meta.hash, asset_hash(&original));
    assert_eq!(
        (meta.format.as_str(), meta.width, meta.height),
        ("png", 3, 2)
    );
    assert_eq!(meta.byte_len, original.len());

    let again = store.put_asset(&original).unwrap();
    assert_eq!(again, meta);

    let asset = store.get_asset(&meta.hash).unwrap().unwrap();
    assert_eq!(asset.bytes, original, "bytes come back unchanged");
    assert_eq!(asset.meta, meta);
    assert_eq!(store.asset_meta(&meta.hash).unwrap(), Some(meta));
    assert_eq!(store.get_asset(&"0".repeat(64)).unwrap(), None);
    assert_eq!(store.get_asset("not-a-hash").unwrap(), None);
}

#[test]
fn rejects_non_images_and_accepts_svg_without_intrinsic_size() {
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    assert!(matches!(
        store.put_asset(b"plain text, not an image"),
        Err(StoreError::UnsupportedImage)
    ));
    let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
    assert_eq!(sniff_image(svg), Some(("svg", 0, 0)));
    assert_eq!(store.put_asset(svg).unwrap().format, "svg");
}

#[test]
fn assets_survive_reopening_the_database() {
    let dir = std::env::temp_dir().join(format!("dendrite-assets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notes.db");
    let _ = std::fs::remove_file(&path);
    let original = png(b"payload");
    let hash = SqliteNoteStore::open(&path)
        .unwrap()
        .put_asset(&original)
        .unwrap()
        .hash;
    let reopened = SqliteNoteStore::open(&path).unwrap();
    assert_eq!(reopened.get_asset(&hash).unwrap().unwrap().bytes, original);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn caches_recognized_text_per_asset() {
    let mut store = SqliteNoteStore::open(":memory:").unwrap();
    let hash = store.put_asset(&png(b"labels")).unwrap().hash;
    assert_eq!(store.asset_text(&hash).unwrap(), None);
    store
        .put_asset_text(&hash, "tesseract", "{\"a\":1}")
        .unwrap();
    store.put_asset_text(&hash, "vision", "{\"a\":2}").unwrap();
    assert_eq!(
        store.asset_text(&hash).unwrap(),
        Some(("vision".into(), "{\"a\":2}".into()))
    );
    // Text for an image that is not stored is ignored rather than orphaned.
    let unknown = "f".repeat(64);
    store.put_asset_text(&unknown, "vision", "{}").unwrap();
    assert_eq!(store.asset_text(&unknown).unwrap(), None);
}

#[test]
fn databases_created_before_the_text_cache_gain_it_on_open() {
    let dir = std::env::temp_dir().join(format!("dendrite-asset-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notes.db");
    let _ = std::fs::remove_file(&path);
    let hash = SqliteNoteStore::open(&path)
        .unwrap()
        .put_asset(&png(b"old"))
        .unwrap()
        .hash;
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE asset_text")
        .unwrap();
    let mut reopened = SqliteNoteStore::open(&path).unwrap();
    reopened.put_asset_text(&hash, "vision", "{}").unwrap();
    assert!(reopened.asset_text(&hash).unwrap().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}
