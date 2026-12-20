use std::collections::{BTreeMap, HashMap};

use gpui::{Context, Window};
use notes_domain::{ControlValue, NoteId, SourceBinding, ViewSpecId};
use notes_eval::{EvaluatedView, compute_drift_signature, normalize_zero};
use notes_i18n::t;

use super::Editor;
use crate::{
    app_state::{Desktop, Result},
    bindings::{self, DocumentEdit},
};
#[cfg(test)]
use std::ops::Range;

#[derive(Default)]
pub(super) struct LiveState {
    slider: Option<Preview>,
    binding_cache: BindingCache,
    eval_cache: Option<EvalCache>,
}

impl LiveState {
    pub(super) fn invalidate_eval(&mut self) {
        self.eval_cache = None;
    }

    pub(super) fn has_pending_slider(&self) -> bool {
        self.slider.is_some()
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum EditTarget {
    Key(String),
    TableCell(String, String),
    Checklist(usize),
}

impl EditTarget {
    fn from_edit(edit: &DocumentEdit) -> Self {
        match edit {
            DocumentEdit::SetNumber { key, .. } => Self::Key(key.clone()),
            DocumentEdit::SetTableCellNumber {
                row_key, column, ..
            }
            | DocumentEdit::SetTableCellText {
                row_key, column, ..
            } => Self::TableCell(row_key.clone(), column.clone()),
            DocumentEdit::SetChecklist { index, .. } => Self::Checklist(*index),
        }
    }
}

struct EvalCache {
    note: NoteId,
    view: ViewSpecId,
    markdown: String,
    referenced_revisions: Vec<(NoteId, i64)>,
    view_controls: BTreeMap<String, ControlValue>,
    filters: HashMap<String, String>,
    result: std::result::Result<EvaluatedView, String>,
}

#[derive(Default)]
struct BindingCache(Option<(String, bindings::Inputs)>);

struct Preview {
    note: NoteId,
    view: Option<ViewSpecId>,
    source: String,
    markdown: Option<String>,
    edits: BTreeMap<EditTarget, DocumentEdit>,
    numbers: BTreeMap<String, f64>,
}

impl Preview {
    fn new(state: &Desktop) -> Option<Self> {
        let note = state.note.as_ref()?;
        Some(Self {
            note: note.id,
            view: state.view.as_ref().map(|view| view.id),
            source: note.markdown.clone(),
            markdown: None,
            edits: BTreeMap::new(),
            numbers: BTreeMap::new(),
        })
    }

    fn current(&self, state: &Desktop) -> bool {
        state
            .note
            .as_ref()
            .is_some_and(|note| note.id == self.note && note.markdown == self.source)
            && state.view.as_ref().map(|view| view.id) == self.view
    }

    fn markdown(&self) -> &str {
        self.markdown.as_deref().unwrap_or(&self.source)
    }

    fn apply_edit(&mut self, edit: DocumentEdit) -> Result<()> {
        let target = EditTarget::from_edit(&edit);
        let previous = self.edits.insert(target.clone(), edit.clone());
        let previous_num = match &edit {
            DocumentEdit::SetNumber { key, value } => self.numbers.insert(key.clone(), *value),
            _ => None,
        };
        let ordered: Vec<DocumentEdit> = self.edits.values().cloned().collect();
        if let Some(markdown) = bindings::apply_edits(&self.source, &ordered) {
            self.markdown = Some(markdown);
            Ok(())
        } else {
            self.edits.remove(&target);
            if let Some(prev) = previous {
                self.edits.insert(target, prev);
            }
            if let DocumentEdit::SetNumber { key, .. } = edit {
                self.numbers.remove(&key);
                if let Some(prev) = previous_num {
                    self.numbers.insert(key, prev);
                }
            }
            Err(t!("views.value_not_writable").into())
        }
    }
}

impl Editor {
    fn live_preview(&self) -> Option<&Preview> {
        self.live
            .slider
            .as_ref()
            .filter(|preview| preview.current(&self.state))
    }

    pub(super) fn live_evaluated(&mut self) -> std::result::Result<EvaluatedView, String> {
        let Some(note) = self.state.note.as_ref() else {
            return Err(t!("views.no_note"));
        };
        let Some(view) = self.state.view.as_ref() else {
            return Err(t!("views.no_view"));
        };
        let (markdown, use_binding_cache) = match self.live_preview() {
            Some(preview) => (preview.markdown().to_owned(), preview.markdown.is_none()),
            None => (note.markdown.clone(), true),
        };
        let referenced_revisions = self.state.referenced_revisions(&view.referenced_notes);
        if let Some(cached) = self.live.eval_cache.as_ref()
            && cached.note == note.id
            && cached.view == view.id
            && cached.markdown == markdown
            && cached.referenced_revisions == referenced_revisions
            && cached.view_controls == view.controls_state
            && cached.filters == self.state.filters
        {
            return cached.result.clone();
        }
        let bindings = use_binding_cache.then(|| self.live.binding_cache.get(&markdown));
        let result = self
            .state
            .evaluated_with_bindings(&markdown, BTreeMap::new(), bindings)
            .map_err(|error| super::error_text::localize(&*error));
        self.live.eval_cache = Some(EvalCache {
            note: note.id,
            view: view.id,
            markdown,
            referenced_revisions,
            view_controls: view.controls_state.clone(),
            filters: self.state.filters.clone(),
            result: result.clone(),
        });
        result
    }

    pub(super) fn live_model(&mut self) -> Option<&bindings::Inputs> {
        let markdown = self.state.note.as_ref()?.markdown.as_str();
        Some(self.live.binding_cache.get(markdown))
    }

    pub(super) fn discard_live_changes(&mut self) {
        self.live.slider = None;
        self.live.invalidate_eval();
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared control mutation path for sliders, selects, checkboxes, radios, and text"
    )]
    pub(super) fn change_control(
        &mut self,
        id: String,
        label: String,
        bind: Option<SourceBinding>,
        value: ControlValue,
        immediate_commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.state.note.as_ref() else {
            return;
        };
        if self
            .live
            .slider
            .as_ref()
            .is_some_and(|preview| !preview.current(&self.state))
        {
            self.live.slider = None;
        }

        let model = self.live.binding_cache.get(&note.markdown);
        let resolved_edit = resolve_control_edit(model, bind.as_ref(), &id, &label, &value);

        if let Some(edit) = resolved_edit {
            let draft = self
                .live
                .slider
                .get_or_insert_with(|| Preview::new(&self.state).unwrap());
            if let Err(error) = draft.apply_edit(edit) {
                self.status.set_error(super::error_text::localize(&*error));
            } else if immediate_commit {
                self.finish_slider(window, cx);
            }
        } else if immediate_commit {
            if let Err(error) = self.state.control(id, value) {
                self.status.set_error(super::error_text::localize(&*error));
            }
        } else if let Err(error) = self.state.stage_control(id, value) {
            self.status.set_error(super::error_text::localize(&*error));
        }
        self.live.invalidate_eval();
        cx.notify();
    }

    pub(super) fn toggle_checklist_item(
        &mut self,
        index: usize,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.note.is_none() {
            return;
        }
        let edit = DocumentEdit::SetChecklist { index, checked };
        let draft = self
            .live
            .slider
            .get_or_insert_with(|| Preview::new(&self.state).unwrap());
        if let Err(error) = draft.apply_edit(edit) {
            self.status.set_error(super::error_text::localize(&*error));
        } else {
            self.finish_slider(window, cx);
        }
        self.live.invalidate_eval();
        cx.notify();
    }

    pub(super) fn finish_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(preview) = self.live.slider.take() {
            if let Err(error) = self.apply_preview(&preview, window, cx) {
                self.status.set_error(super::error_text::localize(&*error));
            }
            cx.notify();
        }
        if let Err(error) = self.state.flush_controls() {
            self.status.set_error(super::error_text::localize(&*error));
            cx.notify();
        }
    }

    fn apply_preview(
        &mut self,
        preview: &Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !preview.current(&self.state) {
            return Err(t!("views.preview_stale").into());
        }
        let edits: Vec<DocumentEdit> = preview.edits.values().cloned().collect();
        if edits.is_empty() {
            return Ok(());
        }
        let updated_doc = notes_eval::apply_edits_to_blocks(&self.blocks.doc, &edits)
            .ok_or(t!("views.editor_apply_failed"))?;
        let preserve_ai =
            compute_drift_signature(&preview.source) == compute_drift_signature(preview.markdown());
        self.push_block_undo();
        self.suppress_ai_reset = preserve_ai;
        self.blocks.doc = updated_doc;
        self.sync_focused_block_input(window, cx);
        self.commit_block_document(window, cx);
        self.suppress_ai_reset = false;
        Ok(())
    }
}

fn resolve_control_edit(
    model: &bindings::Inputs,
    bind: Option<&SourceBinding>,
    id: &str,
    label: &str,
    value: &ControlValue,
) -> Option<DocumentEdit> {
    match value {
        ControlValue::Number(num) => {
            if !num.is_finite() {
                return None;
            }
            let num = normalize_zero(*num);
            if let Some(SourceBinding::TableCell { row_key, column }) = bind {
                let cell = bindings::match_table_cell(model, row_key, column)?;
                cell.number.as_ref()?;
                return Some(DocumentEdit::SetTableCellNumber {
                    row_key: row_key.clone(),
                    column: column.clone(),
                    value: num,
                });
            }
            let binding = bindings::match_control(model, bind, id, label)?;
            Some(DocumentEdit::SetNumber {
                key: binding.key.clone(),
                value: num,
            })
        }
        ControlValue::Bool(checked) => {
            if let Some(SourceBinding::ChecklistItem { index }) = bind
                && bindings::match_checklist(model, *index).is_some()
            {
                return Some(DocumentEdit::SetChecklist {
                    index: *index,
                    checked: *checked,
                });
            }
            None
        }
        ControlValue::Text(text) => match bind {
            Some(SourceBinding::TableCell { row_key, column })
                if bindings::match_table_cell(model, row_key, column).is_some() =>
            {
                Some(DocumentEdit::SetTableCellText {
                    row_key: row_key.clone(),
                    column: column.clone(),
                    value: text.clone(),
                })
            }
            Some(SourceBinding::Key(key)) => {
                let parsed = notes_eval::parse_number(text)?;
                let input = model.0.find_input_by_key(key)?;
                Some(DocumentEdit::SetNumber {
                    key: input.key.clone(),
                    value: parsed.value,
                })
            }
            _ => None,
        },
    }
}

impl BindingCache {
    fn get(&mut self, markdown: &str) -> &bindings::Inputs {
        if self.0.as_ref().is_none_or(|(base, _)| base != markdown) {
            self.0 = Some((markdown.to_owned(), bindings::discover(markdown)));
        }
        &self.0.as_ref().unwrap().1
    }
}

pub(super) fn slider_number(value: f32, min: f64, max: f64, step: f64) -> Option<f64> {
    if !value.is_finite()
        || ![min, max, step].into_iter().all(f64::is_finite)
        || min >= max
        || step <= 0.0
    {
        return None;
    }
    // GPUI reports snapped f32 values; keep their declared decimal precision in note text.
    let snapped = (f64::from(value) / step).round() * step;
    let precision = step
        .to_string()
        .split_once('.')
        .map_or(0, |(_, digits)| digits.len());
    let number = format!("{snapped:.precision$}").parse::<f64>().ok()?;
    number
        .is_finite()
        .then(|| normalize_zero(number.clamp(min, max)))
}

#[cfg(test)]
fn changed_text<'a>(old: &str, new: &'a str) -> Option<(Range<usize>, &'a str)> {
    if old == new {
        return None;
    }
    let start: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let tail: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    Some((start..old.len() - tail, &new[start..new.len() - tail]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf8_to_utf16_offset(text: &str, byte_offset: usize) -> usize {
        text[..byte_offset].encode_utf16().count()
    }

    #[test]
    fn slider_values_keep_declared_precision_before_editing_markdown() {
        assert_eq!(slider_number(7.0 * 0.1_f32, 0.0, 1.0, 0.1), Some(0.7));
        assert_eq!(slider_number(0.1, 0.15, 1.0, 0.1), Some(0.15));
        assert_eq!(slider_number(f32::NAN, 0.0, 1.0, 0.1), None);
        let zero = slider_number(-0.0_f32, -10.0, 10.0, 1.0).unwrap();
        assert!(!zero.is_sign_negative());
    }

    #[test]
    fn changed_text_is_one_unicode_safe_replacement() {
        let source = "💡 Budget\nLunch: $20\nSnack: 7\nEnjoy!";
        let result = "💡 Budget\nLunch: $12\nSnack: 10\nEnjoy!";
        let (range, text) = changed_text(source, result).unwrap();
        assert_eq!(&source[range.clone()], "20\nSnack: 7");
        assert_eq!(text, "12\nSnack: 10");
        assert_eq!(
            utf8_to_utf16_offset(source, range.start)..utf8_to_utf16_offset(source, range.end),
            18..29
        );
        assert_eq!(changed_text(source, source), None);
    }
}
