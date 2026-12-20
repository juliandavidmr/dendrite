//! `ocrs` engine: pure Rust (models run on `rten`), so it works on any platform with nothing
//! installed. It is the last resort: its models are trained mostly on English print and need
//! a one-time ~12 MB download, checked against pinned SHA-256 hashes.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use ocrs::{ImageSource, OcrEngineParams, TextItem};
use rten::Model;
use sha2::{Digest, Sha256};

use crate::{ImageText, OcrEngine, OcrError, TextRegion, is_svg};

const MODEL_BASE_URL: &str = "https://ocrs-models.s3-accelerate.amazonaws.com";
/// `(file, sha256)`; a changed upstream file is rejected rather than run.
const MODELS: [(&str, &str); 2] = [
    (
        "text-detection.onnx",
        "a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe",
    ),
    (
        "text-recognition.onnx",
        "86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5",
    ),
];
/// Overrides where models are kept (and looked for).
pub const MODELS_DIR_ENV: &str = "DENDRITE_OCRS_MODELS";

pub struct OcrsEngine {
    models_dir: PathBuf,
    /// Loaded on first use; a failed load (offline) is retried on the next image.
    engine: Mutex<Option<Arc<ocrs::OcrEngine>>>,
}

impl Default for OcrsEngine {
    fn default() -> Self {
        Self::new(default_models_dir())
    }
}

impl OcrsEngine {
    pub fn new(models_dir: PathBuf) -> Self {
        Self {
            models_dir,
            engine: Mutex::new(None),
        }
    }

    fn engine(&self) -> Result<Arc<ocrs::OcrEngine>, OcrError> {
        let mut slot = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(engine) = slot.as_ref() {
            return Ok(engine.clone());
        }
        let [detection, recognition] =
            MODELS.map(|(file, sha)| ensure_model(&self.models_dir, file, sha));
        let load = |path: PathBuf| Model::load_file(path).map_err(|e| failed(e.to_string()));
        let engine = ocrs::OcrEngine::new(OcrEngineParams {
            detection_model: Some(load(detection?)?),
            recognition_model: Some(load(recognition?)?),
            ..Default::default()
        })
        .map_err(|e| failed(e.to_string()))?;
        Ok(slot.insert(Arc::new(engine)).clone())
    }
}

impl OcrEngine for OcrsEngine {
    fn id(&self) -> &'static str {
        "ocrs"
    }

    fn recognize(&self, image: &[u8]) -> Result<ImageText, OcrError> {
        if is_svg(image) {
            return Err(OcrError::UnsupportedImage);
        }
        let rgb = image::load_from_memory(image)
            .map_err(|_| OcrError::UnsupportedImage)?
            .into_rgb8();
        let (width, height) = rgb.dimensions();
        if width == 0 || height == 0 {
            return Err(OcrError::UnsupportedImage);
        }
        let engine = self.engine()?;
        let source = ImageSource::from_bytes(rgb.as_raw(), (width, height))
            .map_err(|e| failed(e.to_string()))?;
        let input = engine
            .prepare_input(source)
            .map_err(|e| failed(e.to_string()))?;
        let words = engine
            .detect_words(&input)
            .map_err(|e| failed(e.to_string()))?;
        let lines = engine.find_text_lines(&input, &words);
        let texts = engine
            .recognize_text(&input, &lines)
            .map_err(|e| failed(e.to_string()))?;
        let (w, h) = (width as f32, height as f32);
        let regions = texts
            .iter()
            .flatten()
            .map(|line| {
                let rect = line.bounding_rect();
                TextRegion {
                    text: line.to_string(),
                    bbox: [
                        rect.left() as f32 / w,
                        rect.top() as f32 / h,
                        rect.width() as f32 / w,
                        rect.height() as f32 / h,
                    ],
                    // ocrs reports no confidence; single characters are mostly noise.
                    confidence: if line.to_string().trim().chars().count() > 1 {
                        1.0
                    } else {
                        0.0
                    },
                }
            })
            .collect();
        Ok(ImageText::new(self.id(), regions))
    }
}

fn failed(message: String) -> OcrError {
    OcrError::Failed(message)
}

/// Path of a verified model, downloading it with `curl` the first time.
fn ensure_model(dir: &Path, file: &str, sha256: &str) -> Result<PathBuf, OcrError> {
    let path = dir.join(file);
    if path.is_file() && file_sha256(&path).as_deref() == Some(sha256) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir).map_err(|e| failed(e.to_string()))?;
    let partial = dir.join(format!("{file}.part"));
    let status = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
        .args(["-sSfL", "--retry", "2", "-o"])
        .arg(&partial)
        .arg(format!("{MODEL_BASE_URL}/{file}"))
        .status()
        .map_err(|e| failed(format!("cannot run curl to download {file}: {e}")))?;
    if !status.success() {
        let _ = std::fs::remove_file(&partial);
        return Err(failed(format!("downloading {file} failed")));
    }
    if file_sha256(&partial).as_deref() != Some(sha256) {
        let _ = std::fs::remove_file(&partial);
        return Err(failed(format!("{file} does not match its pinned checksum")));
    }
    std::fs::rename(&partial, &path).map_err(|e| failed(e.to_string()))?;
    Ok(path)
}

fn file_sha256(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// The user cache folder (models are re-downloadable, so not app data).
fn default_models_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(MODELS_DIR_ENV) {
        return PathBuf::from(dir);
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let cache = if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library").join("Caches"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".cache")))
    };
    cache
        .unwrap_or_else(std::env::temp_dir)
        .join("Dendrite")
        .join("ocrs-models")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verified_model_is_reused_without_downloading() {
        let dir = std::env::temp_dir().join(format!("dendrite-ocrs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("m.onnx"), b"not a model").unwrap();
        let sha = file_sha256(&dir.join("m.onnx")).unwrap();
        assert_eq!(
            ensure_model(&dir, "m.onnx", &sha).unwrap(),
            dir.join("m.onnx")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
