//! Prints what text recognition finds in an image:
//! `cargo run -p notes-ocr --example ocr -- img.png [vision|tesseract|ocrs]`
//! (no engine name: the system chain, best engine first).
use std::sync::Arc;

use notes_ocr::OcrEngine;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: ocr <image> [engine]");
    let bytes = std::fs::read(&path).expect("read image");
    let engine: Option<Arc<dyn OcrEngine>> = match args.next().as_deref() {
        None => notes_ocr::system_engine(),
        Some("ocrs") => Some(Arc::new(notes_ocr::OcrsEngine::default())),
        Some("tesseract") => notes_ocr::TesseractEngine::detect().map(|e| Arc::new(e) as _),
        #[cfg(target_os = "macos")]
        Some("vision") => Some(Arc::new(notes_ocr::VisionEngine)),
        Some(other) => panic!("unknown engine {other}"),
    };
    let Some(engine) = engine else {
        eprintln!("engine not available");
        std::process::exit(1);
    };
    match engine.recognize(&bytes) {
        Ok(text) => {
            let mut json = text.to_prompt_json(500);
            json["engine"] = text.engine.clone().into();
            println!("{}", serde_json::to_string_pretty(&json).unwrap());
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
