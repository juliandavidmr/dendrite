//! Prints what the system engine recognizes in an image: `cargo run -p notes-ocr --example ocr -- img.png`
fn main() {
    let path = std::env::args().nth(1).expect("usage: ocr <image>");
    let bytes = std::fs::read(&path).expect("read image");
    let Some(engine) = notes_ocr::system_engine() else {
        eprintln!("no text recognition engine available (install tesseract)");
        std::process::exit(1);
    };
    match engine.recognize(&bytes) {
        Ok(text) => println!(
            "{}",
            serde_json::to_string_pretty(&text.to_prompt_json(500)).unwrap()
        ),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
