//! Content-addressed image assets. Bytes are stored exactly as received (no re-encoding,
//! no resampling) and keyed by their SHA-256, so the same image pasted twice is kept once.

use notes_domain::is_asset_hash;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::{SqliteNoteStore, StoreError, now_ms};

/// Largest image accepted, to keep the database and exports manageable.
pub const MAX_ASSET_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetMeta {
    /// Lowercase hex SHA-256 of the original bytes.
    pub hash: String,
    /// File extension of the detected format: `png`, `jpg`, `webp`, `gif`, `bmp`, `tiff`, `svg`.
    pub format: String,
    /// Natural size in pixels; `0` when the format has no intrinsic size (some SVGs).
    pub width: u32,
    pub height: u32,
    pub byte_len: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Asset {
    pub meta: AssetMeta,
    pub bytes: Vec<u8>,
}

/// Detects a supported image format and its natural size without decoding pixels.
pub fn sniff_image(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    use imagesize::ImageType;
    if let Ok(kind) = imagesize::image_type(bytes) {
        let format = match kind {
            ImageType::Png => "png",
            ImageType::Jpeg => "jpg",
            ImageType::Webp => "webp",
            ImageType::Gif => "gif",
            ImageType::Bmp => "bmp",
            ImageType::Tiff => "tiff",
            _ => return None,
        };
        let size = imagesize::blob_size(bytes).ok()?;
        let dim = |v: usize| u32::try_from(v).ok().filter(|v| *v > 0);
        return Some((format, dim(size.width)?, dim(size.height)?));
    }
    is_svg(bytes).then_some(("svg", 0, 0))
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let Ok(text) =
        std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()]))
    else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (text.starts_with("<svg") || text.starts_with("<?xml") || text.starts_with("<!--"))
        && text.contains("<svg")
}

pub fn asset_hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl SqliteNoteStore {
    /// Stores an image losslessly and returns its metadata. Storing bytes that are already
    /// present is a no-op that returns the existing record.
    pub fn put_asset(&mut self, bytes: &[u8]) -> Result<AssetMeta, StoreError> {
        if bytes.len() > MAX_ASSET_BYTES {
            return Err(StoreError::AssetTooLarge {
                max: MAX_ASSET_BYTES,
            });
        }
        let (format, width, height) = sniff_image(bytes).ok_or(StoreError::UnsupportedImage)?;
        let meta = AssetMeta {
            hash: asset_hash(bytes),
            format: format.to_owned(),
            width,
            height,
            byte_len: bytes.len(),
        };
        self.0.execute(
            "INSERT INTO assets (hash, format, width, height, byte_len, bytes, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(hash) DO NOTHING",
            params![
                meta.hash,
                meta.format,
                meta.width,
                meta.height,
                meta.byte_len as i64,
                bytes,
                now_ms()
            ],
        )?;
        Ok(meta)
    }

    pub fn asset_meta(&self, hash: &str) -> Result<Option<AssetMeta>, StoreError> {
        if !is_asset_hash(hash) {
            return Ok(None);
        }
        Ok(self
            .0
            .prepare_cached(
                "SELECT hash, format, width, height, byte_len FROM assets WHERE hash = ?1",
            )?
            .query_row([hash], |row| {
                Ok(AssetMeta {
                    hash: row.get(0)?,
                    format: row.get(1)?,
                    width: row.get(2)?,
                    height: row.get(3)?,
                    byte_len: row.get::<_, i64>(4)? as usize,
                })
            })
            .optional()?)
    }

    /// The original bytes exactly as stored.
    pub fn get_asset(&self, hash: &str) -> Result<Option<Asset>, StoreError> {
        if !is_asset_hash(hash) {
            return Ok(None);
        }
        Ok(self
            .0
            .prepare_cached(
                "SELECT hash, format, width, height, byte_len, bytes FROM assets WHERE hash = ?1",
            )?
            .query_row([hash], |row| {
                Ok(Asset {
                    meta: AssetMeta {
                        hash: row.get(0)?,
                        format: row.get(1)?,
                        width: row.get(2)?,
                        height: row.get(3)?,
                        byte_len: row.get::<_, i64>(4)? as usize,
                    },
                    bytes: row.get(5)?,
                })
            })
            .optional()?)
    }
}

impl SqliteNoteStore {
    /// Caches text recognized in an asset (`text_json` is the engine's result, opaque here).
    /// Recognition is deterministic per bytes, so the content hash is the cache key.
    pub fn put_asset_text(
        &mut self,
        hash: &str,
        engine: &str,
        text_json: &str,
    ) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT INTO asset_text (hash, engine, text_json, created_at_ms)
             SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM assets WHERE hash = ?1)
             ON CONFLICT(hash) DO UPDATE SET engine = excluded.engine,
                 text_json = excluded.text_json, created_at_ms = excluded.created_at_ms",
            params![hash, engine, text_json, now_ms()],
        )?;
        Ok(())
    }

    /// `(engine, text_json)` cached for an asset.
    pub fn asset_text(&self, hash: &str) -> Result<Option<(String, String)>, StoreError> {
        Ok(self
            .0
            .prepare_cached("SELECT engine, text_json FROM asset_text WHERE hash = ?1")?
            .query_row([hash], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?)
    }
}
