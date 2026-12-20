//! On-device text recognition for images in notes.
//!
//! The recognized text (with where each line sits in the image) is extra context for the AI:
//! a screenshot of a table, a labeled diagram or a photographed page can then be read and
//! reasoned about like the note's own text. Nothing leaves the machine to recognize it.
//!
//! Engines, best first:
//! - macOS: Apple's Vision framework (built in, no setup).
//! - Any platform: the Tesseract command-line tool when it is installed.
//! - Fallback everywhere: `ocrs` (pure Rust; downloads its ~12 MB models on first use).

use std::{fmt, sync::Arc};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

mod ocrs;
mod tesseract;
#[cfg(target_os = "macos")]
mod vision;

pub use ocrs::{MODELS_DIR_ENV, OcrsEngine};
pub use tesseract::{TesseractEngine, parse_tsv};
#[cfg(target_os = "macos")]
pub use vision::VisionEngine;

/// One line of recognized text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextRegion {
    pub text: String,
    /// `[x, y, width, height]` as fractions (0–1) of the image size, origin at the top-left.
    pub bbox: [f32; 4],
    /// Engine confidence, 0–1.
    pub confidence: f32,
}

/// Everything recognized in one image, in reading order (top to bottom, then left to right).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageText {
    /// Engine that produced the result (`vision`, `tesseract`), so a better engine can redo it.
    pub engine: String,
    pub regions: Vec<TextRegion>,
}

/// Regions below this confidence are mostly noise (texture read as letters).
const MIN_CONFIDENCE: f32 = 0.3;

impl ImageText {
    pub fn new(engine: impl Into<String>, regions: Vec<TextRegion>) -> Self {
        let mut regions: Vec<TextRegion> = regions
            .into_iter()
            .filter_map(|mut region| {
                region.text = region.text.split_whitespace().collect::<Vec<_>>().join(" ");
                region.bbox = region.bbox.map(|v| v.clamp(0.0, 1.0));
                (!region.text.is_empty() && region.confidence >= MIN_CONFIDENCE).then_some(region)
            })
            .collect();
        sort_reading_order(&mut regions);
        Self {
            engine: engine.into(),
            regions,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    /// All text, one region per line, in reading order.
    pub fn plain_text(&self) -> String {
        self.regions
            .iter()
            .map(|region| region.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Compact model-facing form: the full text plus up to `max_regions` positioned lines
    /// (boxes rounded to 3 decimals), so the model can tell which label points where.
    pub fn to_prompt_json(&self, max_regions: usize) -> Value {
        let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
        let regions: Vec<Value> = self
            .regions
            .iter()
            .take(max_regions)
            .map(|region| json!({ "text": region.text, "box": region.bbox.map(round) }))
            .collect();
        let mut out = json!({ "text": self.plain_text(), "regions": regions });
        if self.regions.len() > max_regions {
            out["regions_truncated"] = json!(self.regions.len() - max_regions);
        }
        out
    }
}

/// Rows are regions whose vertical centers fall within the first one's height; each row reads
/// left to right. Engines report lines in their own order (Vision: by block, often columns).
fn sort_reading_order(regions: &mut [TextRegion]) {
    regions.sort_by(|a, b| a.bbox[1].total_cmp(&b.bbox[1]));
    let mut start = 0;
    while start < regions.len() {
        let top = regions[start].bbox[1];
        let bottom = top + regions[start].bbox[3].max(f32::EPSILON);
        let mut end = start + 1;
        while end < regions.len() {
            let center = regions[end].bbox[1] + regions[end].bbox[3] / 2.0;
            if center > bottom {
                break;
            }
            end += 1;
        }
        regions[start..end].sort_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]));
        start = end;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OcrError {
    /// The engine cannot read this kind of image (e.g. SVG).
    UnsupportedImage,
    Failed(String),
}

impl fmt::Display for OcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedImage => {
                f.write_str("image format not supported for text recognition")
            }
            Self::Failed(message) => write!(f, "text recognition failed: {message}"),
        }
    }
}

impl std::error::Error for OcrError {}

pub trait OcrEngine: Send + Sync {
    /// Stable id stored next to results (`vision`, `tesseract`).
    fn id(&self) -> &'static str;
    /// Recognizes text in encoded image bytes (PNG, JPEG, …). Blocking: call off the UI thread.
    fn recognize(&self, image: &[u8]) -> Result<ImageText, OcrError>;
}

/// The engines available on this machine, best first, tried in order until one succeeds.
/// `ocrs` closes the chain, so there is always an engine (it only needs its models).
pub fn system_engine() -> Option<Arc<dyn OcrEngine>> {
    let mut engines: Vec<Arc<dyn OcrEngine>> = Vec::new();
    #[cfg(target_os = "macos")]
    engines.push(Arc::new(VisionEngine));
    if let Some(tesseract) = TesseractEngine::detect() {
        engines.push(Arc::new(tesseract));
    }
    engines.push(Arc::new(OcrsEngine::default()));
    Some(Arc::new(FallbackEngine::new(engines)))
}

/// Tries each engine in order and returns the first success; the result's `engine` names the
/// one that answered. An empty result is a success: the image has no text.
pub struct FallbackEngine {
    engines: Vec<Arc<dyn OcrEngine>>,
}

impl FallbackEngine {
    pub fn new(engines: Vec<Arc<dyn OcrEngine>>) -> Self {
        Self { engines }
    }
}

impl OcrEngine for FallbackEngine {
    fn id(&self) -> &'static str {
        "fallback"
    }

    fn recognize(&self, image: &[u8]) -> Result<ImageText, OcrError> {
        let mut last = OcrError::Failed("no text recognition engine".into());
        for engine in &self.engines {
            match engine.recognize(image) {
                Ok(text) => return Ok(text),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}

/// SVG is text already (and no engine here rasterizes it).
pub(crate) fn is_svg(image: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&image[..image.len().min(512)]);
    head.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scripted(&'static str, Result<&'static str, OcrError>);

    impl OcrEngine for Scripted {
        fn id(&self) -> &'static str {
            self.0
        }

        fn recognize(&self, _: &[u8]) -> Result<ImageText, OcrError> {
            self.1.clone().map(|text| {
                let regions = (!text.is_empty())
                    .then(|| region(text, 0.0, 0.0))
                    .into_iter()
                    .collect();
                ImageText::new(self.0, regions)
            })
        }
    }

    #[test]
    fn fallback_uses_the_first_engine_that_succeeds() {
        let chain = |engines: Vec<Scripted>| {
            FallbackEngine::new(
                engines
                    .into_iter()
                    .map(|e| Arc::new(e) as Arc<dyn OcrEngine>)
                    .collect(),
            )
        };
        let failing = || Scripted("vision", Err(OcrError::Failed("x".into())));
        let text = chain(vec![failing(), Scripted("ocrs", Ok("hola"))])
            .recognize(b"")
            .unwrap();
        assert_eq!(
            (text.engine.as_str(), text.plain_text().as_str()),
            ("ocrs", "hola")
        );
        // No text is an answer, not a failure: later engines are not asked.
        let text = chain(vec![
            Scripted("vision", Ok("")),
            Scripted("ocrs", Ok("ruido")),
        ])
        .recognize(b"")
        .unwrap();
        assert_eq!(text.engine, "vision");
        assert!(text.is_empty());
        let unsupported = chain(vec![Scripted("ocrs", Err(OcrError::UnsupportedImage))]);
        assert_eq!(unsupported.recognize(b""), Err(OcrError::UnsupportedImage));
    }

    fn region(text: &str, x: f32, y: f32) -> TextRegion {
        TextRegion {
            text: text.into(),
            bbox: [x, y, 0.1, 0.04],
            confidence: 0.9,
        }
    }

    #[test]
    fn orders_rows_top_to_bottom_and_left_to_right() {
        let text = ImageText::new(
            "test",
            vec![
                region("right", 0.6, 0.101),
                region("below", 0.1, 0.5),
                region("left", 0.1, 0.1),
            ],
        );
        assert_eq!(text.plain_text(), "left\nright\nbelow");
    }

    #[test]
    fn drops_noise_and_normalizes_whitespace() {
        let mut noisy = region("~~", 0.0, 0.0);
        noisy.confidence = 0.1;
        let text = ImageText::new(
            "test",
            vec![
                noisy,
                region("  Vena   porta ", 0.0, 0.2),
                region("   ", 0.0, 0.3),
            ],
        );
        assert_eq!(text.plain_text(), "Vena porta");
    }

    #[test]
    fn prompt_json_rounds_boxes_and_reports_truncation() {
        let text = ImageText::new(
            "test",
            vec![region("a", 0.123_456, 0.1), region("b", 0.2, 0.5)],
        );
        let json = text.to_prompt_json(1);
        assert_eq!(json["text"], "a\nb");
        assert_eq!(json["regions"][0]["box"][0], 0.123);
        assert_eq!(json["regions"].as_array().unwrap().len(), 1);
        assert_eq!(json["regions_truncated"], 1);
    }
}
