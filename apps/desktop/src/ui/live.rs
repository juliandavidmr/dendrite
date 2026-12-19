use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
};

use gpui::{Context, EntityInputHandler, Window};
use notes_domain::{ControlValue, NoteId, SourceBinding, ViewSpecId};
use notes_eval::{EvaluatedView, compute_drift_signature, normalize_zero};

use super::{Editor, report, utf8_to_utf16_offset};
use crate::{
    app_state::{Desktop, Result},
    bindings::{self, DocumentEdit, NumericBinding},
};

#[derive(Default)]
pub(super) struct LiveState {
    scenario: Option<Preview>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WhatIfDiff {
    pub line: usize,
    label: String,
    pub old_token: String,
    pub new_token: String,
}

impl WhatIfDiff {
    pub(super) fn summary(&self) -> String {
        format!("{}: {} → {}", self.label, self.old_token, self.new_token)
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
    preview_controls: BTreeMap<String, ControlValue>,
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
    controls: BTreeMap<String, ControlValue>,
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
            controls: BTreeMap::new(),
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
            Err("This value cannot be written to the note".into())
        }
    }
}

impl Editor {
    fn live_preview(&self) -> Option<&Preview> {
        self.live
            .scenario
            .as_ref()
            .or(self.live.slider.as_ref())
            .filter(|preview| preview.current(&self.state))
    }

    pub(super) fn live_evaluated(&mut self) -> std::result::Result<EvaluatedView, String> {
        let Some(note) = self.state.note.as_ref() else {
            return Err("No note selected".into());
        };
        let Some(view) = self.state.view.as_ref() else {
            return Err("No active Derived View".into());
        };
        let (markdown, preview_controls, use_binding_cache) = match self.live_preview() {
            Some(preview) => (
                preview.markdown().to_owned(),
                preview.controls.clone(),
                preview.markdown.is_none(),
            ),
            None => (note.markdown.clone(), BTreeMap::new(), true),
        };
        let referenced_revisions = self.state.referenced_revisions(&view.referenced_notes);
        if let Some(cached) = self.live.eval_cache.as_ref()
            && cached.note == note.id
            && cached.view == view.id
            && cached.markdown == markdown
            && cached.referenced_revisions == referenced_revisions
            && cached.preview_controls == preview_controls
            && cached.view_controls == view.controls_state
            && cached.filters == self.state.filters
        {
            return cached.result.clone();
        }
        let bindings = use_binding_cache.then(|| self.live.binding_cache.get(&markdown));
        let result = self
            .state
            .evaluated_with_bindings(&markdown, preview_controls.clone(), bindings)
            .map_err(|error| error.to_string());
        self.live.eval_cache = Some(EvalCache {
            note: note.id,
            view: view.id,
            markdown,
            referenced_revisions,
            preview_controls,
            view_controls: view.controls_state.clone(),
            filters: self.state.filters.clone(),
            result: result.clone(),
        });
        result
    }

    pub(super) fn live_bindings(&mut self) -> &[NumericBinding] {
        let Some(note) = self.state.note.as_ref() else {
            return &[];
        };
        self.live.binding_cache.get(&note.markdown)
    }

    pub(super) fn live_model(&mut self) -> Option<&bindings::Inputs> {
        let markdown = self.state.note.as_ref()?.markdown.as_str();
        Some(self.live.binding_cache.get(markdown))
    }

    pub(super) fn live_number(&self, key: &str, committed: f64) -> f64 {
        self.live_preview()
            .and_then(|preview| preview.numbers.get(key).copied())
            .unwrap_or(committed)
    }

    pub(super) fn what_if_diffs(&self) -> Vec<WhatIfDiff> {
        let Some(preview) = self
            .live
            .scenario
            .as_ref()
            .filter(|preview| preview.current(&self.state))
        else {
            return Vec::new();
        };
        let Some(updated_md) = preview.markdown.as_deref() else {
            return Vec::new();
        };
        compute_what_if_diffs(&preview.source, updated_md)
    }

    pub(super) fn scenario_control_changes(&self) -> Vec<String> {
        let Some(preview) = self
            .live
            .scenario
            .as_ref()
            .filter(|p| p.current(&self.state))
        else {
            return Vec::new();
        };
        let Some(view) = &self.state.view else {
            return Vec::new();
        };
        let display = |value: &ControlValue| match value {
            ControlValue::Text(s) => s.clone(),
            ControlValue::Number(n) => n.to_string(),
            ControlValue::Bool(b) => if *b { "On" } else { "Off" }.into(),
        };
        preview
            .controls
            .iter()
            .filter_map(|(id, value)| {
                let old = view.controls_state.get(id);
                (old != Some(value)).then(|| {
                    format!(
                        "{id}: {} → {}",
                        old.map(display).unwrap_or_else(|| "Default".into()),
                        display(value)
                    )
                })
            })
            .collect()
    }

    pub(super) fn is_scenario(&self) -> bool {
        self.live
            .scenario
            .as_ref()
            .is_some_and(|preview| preview.current(&self.state))
    }

    pub(super) fn toggle_scenario(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_scenario() {
            self.discard_scenario(window, cx);
        } else {
            self.cancel_job();
            self.finish_slider(window, cx);
            self.live.scenario = Preview::new(&self.state);
            cx.notify();
        }
    }

    pub(super) fn discard_scenario(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.live.scenario = None;
        self.live.invalidate_eval();
        cx.notify();
    }

    pub(super) fn discard_live_changes(&mut self) {
        self.live.slider = None;
        self.live.scenario = None;
        self.live.invalidate_eval();
    }

    pub(super) fn change_binding_number(
        &mut self,
        key: String,
        value: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.state.note.as_ref() else {
            return;
        };
        if !value.is_finite() || note.markdown != self.input.read(cx).value().as_ref() {
            return;
        }
        let value = normalize_zero(value);
        if !self.is_scenario() {
            self.live.scenario = None;
        }
        if self
            .live
            .slider
            .as_ref()
            .is_some_and(|preview| !preview.current(&self.state))
        {
            self.live.slider = None;
        }
        let model = self.live.binding_cache.get(&note.markdown);
        let Some(binding) = model.iter().find(|input| input.key == key) else {
            return;
        };
        let edit = DocumentEdit::SetNumber {
            key: binding.key.clone(),
            value,
        };
        let draft = self.live.scenario.as_mut().unwrap_or_else(|| {
            self.live
                .slider
                .get_or_insert_with(|| Preview::new(&self.state).unwrap())
        });
        if let Err(error) = draft.apply_edit(edit) {
            self.status = error.to_string().into();
        } else if self.live.scenario.is_none() {
            self.finish_slider(window, cx);
        }
        self.live.invalidate_eval();
        cx.notify();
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
        if note.markdown != self.input.read(cx).value().as_ref() {
            return;
        }
        if !self.is_scenario() {
            self.live.scenario = None;
        }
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
            let draft = self.live.scenario.as_mut().unwrap_or_else(|| {
                self.live
                    .slider
                    .get_or_insert_with(|| Preview::new(&self.state).unwrap())
            });
            if let Err(error) = draft.apply_edit(edit) {
                self.status = error.to_string().into();
            } else if immediate_commit && self.live.scenario.is_none() {
                self.finish_slider(window, cx);
            }
        } else if let Some(preview) = &mut self.live.scenario {
            preview.controls.insert(id, value);
        } else if immediate_commit {
            if let Err(error) = self.state.control(id, value) {
                self.status = error.to_string().into();
            }
        } else if let Err(error) = self.state.stage_control(id, value) {
            self.status = error.to_string().into();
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
        let Some(note) = self.state.note.as_ref() else {
            return;
        };
        if note.markdown != self.input.read(cx).value().as_ref() {
            return;
        }
        if !self.is_scenario() {
            self.live.scenario = None;
        }
        let edit = DocumentEdit::SetChecklist { index, checked };
        let draft = self.live.scenario.as_mut().unwrap_or_else(|| {
            self.live
                .slider
                .get_or_insert_with(|| Preview::new(&self.state).unwrap())
        });
        if let Err(error) = draft.apply_edit(edit) {
            self.status = error.to_string().into();
        } else if self.live.scenario.is_none() {
            self.finish_slider(window, cx);
        }
        self.live.invalidate_eval();
        cx.notify();
    }

    pub(super) fn finish_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(preview) = self.live.slider.take() {
            if let Err(error) = self.apply_preview(&preview, window, cx) {
                self.status = error.to_string().into();
            }
            cx.notify();
        }
        if let Err(error) = self.state.flush_controls() {
            self.status = error.to_string().into();
            cx.notify();
        }
    }

    pub(super) fn commit_scenario(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(preview) = self.live.scenario.take() {
            match self.apply_preview(&preview, window, cx) {
                Ok(()) => {
                    let result = (|| -> Result<()> {
                        for (id, value) in preview.controls {
                            self.state.stage_control(id, value)?;
                        }
                        self.state.flush_controls()
                    })();
                    self.live.invalidate_eval();
                    report(&mut self.status, result, "What-if changes committed");
                }
                Err(error) => {
                    self.live.scenario = Some(preview);
                    self.status = error.to_string().into();
                }
            }
            cx.notify();
        }
    }

    fn apply_preview(
        &mut self,
        preview: &Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let actual = self.input.read(cx).value();
        if !preview.current(&self.state) || actual.as_ref() != preview.source {
            return Err("The note or view changed; no preview changes were applied".into());
        }
        let markdown = preview.markdown();
        if let Some((range, replacement)) = changed_text(&actual, markdown) {
            let preserve_ai = compute_drift_signature(&actual) == compute_drift_signature(markdown);
            let utf16 = utf8_to_utf16_offset(&actual, range.start)
                ..utf8_to_utf16_offset(&actual, range.end);
            self.suppress_ai_reset = preserve_ai;
            self.input.update(cx, |input, cx| {
                input.replace_text_in_range(Some(utf16), replacement, window, cx);
            });
            if self.input.read(cx).value().as_ref() != markdown {
                self.suppress_ai_reset = false;
                return Err("The editor did not accept the numeric changes".into());
            }
            self.edit(window, cx);
            self.suppress_ai_reset = false;
            self.sync_split_texts(window, cx);
        }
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

fn compute_what_if_diffs(source: &str, updated: &str) -> Vec<WhatIfDiff> {
    let old_model = bindings::parse_document(source);
    let new_model = bindings::parse_document(updated);
    let mut diffs = Vec::new();
    for old_input in &old_model.inputs {
        if let Some(new_input) = new_model.find_input_by_key(&old_input.key) {
            let old_tok = &source[old_input.range.clone()];
            let new_tok = &updated[new_input.range.clone()];
            if old_tok != new_tok {
                let prefix = old_input
                    .format
                    .currency
                    .map(String::from)
                    .unwrap_or_default();
                diffs.push(WhatIfDiff {
                    line: old_input.line,
                    label: old_input.label.clone(),
                    old_token: format!("{prefix}{old_tok}"),
                    new_token: format!("{prefix}{new_tok}"),
                });
            }
        }
    }
    for old_cell in &old_model.table_cells {
        if let Some(new_cell) = new_model.match_table_cell(&old_cell.row_key, &old_cell.column_key)
            && old_cell.text != new_cell.text
        {
            diffs.push(WhatIfDiff {
                line: old_cell.line,
                label: format!("{} / {}", old_cell.row_key, old_cell.column_key),
                old_token: old_cell.text.clone(),
                new_token: new_cell.text.clone(),
            });
        }
    }
    for old_item in &old_model.checklist_items {
        if let Some(new_item) = new_model.match_checklist(old_item.index)
            && old_item.checked != new_item.checked
        {
            diffs.push(WhatIfDiff {
                line: old_item.line,
                label: old_item.text.clone(),
                old_token: if old_item.checked { "[x]" } else { "[ ]" }.to_owned(),
                new_token: if new_item.checked { "[x]" } else { "[ ]" }.to_owned(),
            });
        }
    }
    diffs
}

impl BindingCache {
    fn get(&mut self, markdown: &str) -> &bindings::Inputs {
        if self.0.as_ref().is_none_or(|(base, _)| base != markdown) {
            self.0 = Some((markdown.to_owned(), bindings::discover(markdown)));
        }
        &self.0.as_ref().unwrap().1
    }
}

pub(super) fn step_number(current: f64, delta: f64, source_token: &str) -> Option<f64> {
    if !current.is_finite() || !delta.is_finite() {
        return None;
    }
    let precision = source_token
        .split_once('.')
        .map_or(0, |(_, digits)| digits.len())
        .max(
            delta
                .to_string()
                .split_once('.')
                .map_or(0, |(_, digits)| digits.len()),
        )
        .max(
            current
                .to_string()
                .split_once('.')
                .map_or(0, |(_, digits)| digits.len()),
        )
        .min(6);
    let number = format!("{:.precision$}", current + delta)
        .parse::<f64>()
        .ok()?;
    number.is_finite().then(|| normalize_zero(number))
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

    #[test]
    fn slider_values_keep_declared_precision_before_editing_markdown() {
        assert_eq!(slider_number(7.0 * 0.1_f32, 0.0, 1.0, 0.1), Some(0.7));
        assert_eq!(slider_number(0.1, 0.15, 1.0, 0.1), Some(0.15));
        assert_eq!(slider_number(f32::NAN, 0.0, 1.0, 0.1), None);
        let zero = slider_number(-0.0_f32, -10.0, 10.0, 1.0).unwrap();
        assert!(!zero.is_sign_negative());
    }

    #[test]
    fn step_number_avoids_float_drift_and_negative_zero() {
        assert_eq!(step_number(1.2, -1.0, "1.2"), Some(0.2));
        assert_eq!(step_number(0.1, 0.2, "0.1"), Some(0.3));
        assert_eq!(step_number(0.65, -0.05, "0.65"), Some(0.6));
        assert_eq!(
            step_number(820_000.0, -10_000.0, "820.000"),
            Some(810_000.0)
        );
        let zero = step_number(-1.0, 1.0, "-1").unwrap();
        assert_eq!(zero, 0.0);
        assert!(!zero.is_sign_negative());
    }

    #[test]
    fn scenario_commit_is_one_unicode_safe_editor_replacement() {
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

    #[test]
    fn what_if_diffs_report_changed_inputs_cells_and_checklists() {
        let source = "- Arriendo: $820.000\n| Infra | 4500 |\n- [ ] Ship\n";
        let updated = "- Arriendo: $750.000\n| Infra | 5000 |\n- [x] Ship\n";
        let diffs = compute_what_if_diffs(source, updated);
        assert_eq!(diffs.len(), 2); // Table has no separator row here so only input + checklist
        assert_eq!(diffs[0].summary(), "Arriendo: $820.000 → $750.000");
        assert_eq!(diffs[0].old_token, "$820.000");
        assert_eq!(diffs[0].new_token, "$750.000");
        assert_eq!(diffs[1].old_token, "[ ]");
        assert_eq!(diffs[1].new_token, "[x]");
    }
}
