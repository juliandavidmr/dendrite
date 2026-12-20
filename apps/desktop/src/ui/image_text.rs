//! Text recognized on-device in the open note's images, handed to the AI as context.
//!
//! Recognition runs in the background once per image (results are cached by content hash in
//! the database), and the proactive analysis waits for it like it waits for tool facts, so a
//! pasted screenshot is read before the AI looks at the note.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, OnceLock},
};

use gpui::{Context, Task, Window};
use notes_domain::{ASSET_URL_SCHEME, NoteId, is_asset_hash};
use notes_ocr::{ImageText, OcrEngine};
use serde_json::{Value, json};

use super::Editor;

/// Positioned lines sent per image; the full text is always included.
const MAX_REGIONS_PER_IMAGE: usize = 150;
/// Images described per note, in document order.
const MAX_IMAGES: usize = 12;

#[derive(Default)]
pub(super) struct ImageTextState {
    /// Replaces the system engine (tests).
    pub engine: Option<Arc<dyn OcrEngine>>,
    /// hash → text; `None` when nothing was recognized or no engine could read it.
    texts: HashMap<String, Option<ImageText>>,
    pending: HashSet<String>,
    job: Option<Task<()>>,
}

fn system_engine() -> Option<Arc<dyn OcrEngine>> {
    static ENGINE: OnceLock<Option<Arc<dyn OcrEngine>>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            if cfg!(test) {
                None
            } else {
                notes_ocr::system_engine()
            }
        })
        .clone()
}

/// `(line, asset hash, alt)` for each image line of the note, first occurrence only.
pub(super) fn note_images(markdown: &str) -> Vec<(usize, &str, &str)> {
    let mut seen = HashSet::new();
    markdown
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let line = line.trim();
            let start = line.find(&format!("]({ASSET_URL_SCHEME}"))?;
            let hash = line.get(start + 2 + ASSET_URL_SCHEME.len()..)?.get(..64)?;
            let alt = line
                .strip_prefix("![")
                .and_then(|rest| rest.get(..start - 2))?;
            (is_asset_hash(hash) && seen.insert(hash)).then_some((index, hash, alt))
        })
        .collect()
}

impl Editor {
    /// Recognizes text in the open note's images that have none cached yet.
    pub(super) fn schedule_image_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.image_text.job.is_some() {
            // The running job looks for new images when it finishes.
            return;
        }
        let Some(note) = self.state.note.as_ref() else {
            return;
        };
        let hashes: Vec<String> = note_images(&note.markdown)
            .into_iter()
            .map(|(_, hash, _)| hash.to_owned())
            .filter(|hash| !self.image_text.texts.contains_key(hash))
            .collect();
        let mut work = Vec::new();
        for hash in hashes {
            if let Ok(Some(text)) = self.state.image_text(&hash) {
                self.image_text.texts.insert(hash, Some(text));
            } else if let Ok(Some(asset)) = self.state.image_asset(&hash) {
                work.push((hash, asset.bytes));
            } else {
                self.image_text.texts.insert(hash, None);
            }
        }
        if work.is_empty() {
            return;
        }
        self.image_text
            .pending
            .extend(work.iter().map(|(hash, _)| hash.clone()));
        let engine = self.image_text.engine.clone();
        let executor = cx.background_executor().clone();
        self.image_text.job = Some(cx.spawn_in(window, async move |this, cx| {
            let results = executor
                .spawn(async move {
                    let engine = engine.or_else(system_engine);
                    work.into_iter()
                        .map(|(hash, bytes)| {
                            let result = engine.as_ref().map(|engine| engine.recognize(&bytes));
                            (hash, result)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.image_text.job = None;
                for (hash, result) in results {
                    editor.image_text.pending.remove(&hash);
                    let text = match result {
                        Some(Ok(text)) => {
                            // An empty result is cached too: the image has no text to find.
                            let _ = editor.state.save_image_text(&hash, &text);
                            (!text.is_empty()).then_some(text)
                        }
                        // No engine, or this one failed: try again next session.
                        None | Some(Err(_)) => None,
                    };
                    editor.image_text.texts.insert(hash, text);
                }
                editor.refresh_analysis_for_context(window, cx);
                editor.schedule_image_text(window, cx);
                cx.notify();
            });
        }));
    }

    /// Whether text is still being recognized in one of the note's images.
    pub(super) fn image_text_pending(&self, note_id: NoteId) -> bool {
        if self.image_text.pending.is_empty() {
            return false;
        }
        self.state
            .note
            .as_ref()
            .filter(|note| note.id == note_id)
            .is_some_and(|note| {
                note_images(&note.markdown)
                    .iter()
                    .any(|(_, hash, _)| self.image_text.pending.contains(*hash))
            })
    }

    /// Model-facing description of the text found in the note's images.
    pub(super) fn image_text_sidecar(&self) -> Option<Value> {
        let note = self.state.note.as_ref()?;
        let images: Vec<Value> = note_images(&note.markdown)
            .into_iter()
            .filter_map(|(line, hash, alt)| {
                let text = self.image_text.texts.get(hash)?.as_ref()?;
                let mut entry = text.to_prompt_json(MAX_REGIONS_PER_IMAGE);
                entry["line"] = json!(line);
                if !alt.is_empty() {
                    entry["alt"] = json!(alt);
                }
                Some(entry)
            })
            .take(MAX_IMAGES)
            .collect();
        (!images.is_empty()).then(|| Value::Array(images))
    }

    /// Everything the AI gets besides the note: tool facts and recognized image text.
    pub(super) fn ai_sidecar(&self) -> Option<Value> {
        let mut sidecar = self.context_sidecar();
        if let Some(images) = self.image_text_sidecar() {
            match sidecar.as_mut().and_then(Value::as_object_mut) {
                Some(object) => {
                    object.insert("images".into(), images);
                }
                None => sidecar = Some(json!({ "images": images })),
            }
        }
        sidecar
    }

    /// Context the AI should wait for before analyzing the note.
    pub(super) fn ai_context_pending(&self, note_id: NoteId) -> bool {
        self.context_pending(note_id) || self.image_text_pending(note_id)
    }
}

#[cfg(test)]
mod tests {
    use super::note_images;

    #[test]
    fn finds_each_image_once_with_its_line_and_alt() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let md = format!(
            "# Hígado\n![Lámina 1](dendrite-asset:{a}.png#w=50)\ntexto\n![](dendrite-asset:{b}.jpg)\n![copia](dendrite-asset:{a}.png)\n![x](dendrite-asset:short.png)"
        );
        assert_eq!(
            note_images(&md),
            vec![(1, a.as_str(), "Lámina 1"), (3, b.as_str(), "")]
        );
    }
}
