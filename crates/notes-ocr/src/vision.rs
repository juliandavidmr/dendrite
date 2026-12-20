//! Apple Vision engine (`VNRecognizeTextRequest`), built into macOS: accurate, multilingual,
//! with language correction and per-line bounding boxes.

use objc2::{AnyThread, rc::autoreleasepool};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

use crate::{ImageText, OcrEngine, OcrError, TextRegion, is_svg};

pub struct VisionEngine;

impl OcrEngine for VisionEngine {
    fn id(&self) -> &'static str {
        "vision"
    }

    fn recognize(&self, image: &[u8]) -> Result<ImageText, OcrError> {
        if is_svg(image) {
            return Err(OcrError::UnsupportedImage);
        }
        // Background threads have no autorelease pool of their own.
        autoreleasepool(|_| recognize(image)).map(|regions| ImageText::new(self.id(), regions))
    }
}

fn recognize(image: &[u8]) -> Result<Vec<TextRegion>, OcrError> {
    let data = NSData::with_bytes(image);
    let options = NSDictionary::new();
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &data,
        &options,
    );
    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(true);
    request.setAutomaticallyDetectsLanguage(true);
    let as_request: &VNRequest = &request;
    let requests = NSArray::from_slice(&[as_request]);
    handler
        .performRequests_error(&requests)
        .map_err(|error| OcrError::Failed(error.localizedDescription().to_string()))?;
    let Some(observations) = request.results() else {
        return Ok(Vec::new());
    };
    Ok(observations
        .iter()
        .filter_map(|observation| {
            let candidate = observation.topCandidates(1).firstObject()?;
            // SAFETY: a plain property read on a live observation.
            let rect = unsafe { observation.boundingBox() };
            let (x, y) = (rect.origin.x as f32, rect.origin.y as f32);
            let (w, h) = (rect.size.width as f32, rect.size.height as f32);
            Some(TextRegion {
                text: candidate.string().to_string(),
                // Vision's origin is bottom-left; flip to top-left.
                bbox: [x, 1.0 - y - h, w, h],
                confidence: candidate.confidence(),
            })
        })
        .collect())
}
