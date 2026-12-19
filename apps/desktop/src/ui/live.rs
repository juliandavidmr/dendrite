use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
};

use gpui::{Context, EntityInputHandler, Window};
use notes_domain::{ControlValue, NoteId, ViewSpecId};
use notes_eval::EvaluatedView;

use super::{Editor, report, utf8_to_utf16_offset};
use crate::{
    app_state::{Desktop, Result},
    bindings::{self, NumericBinding},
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

pub(super) enum NumberTarget {
    Slider { id: String, label: String },
    Binding(String),
}

struct EvalCache {
    note: NoteId,
    view: ViewSpecId,
    markdown: String,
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

    fn set_number(&mut self, bindings: &[NumericBinding], key: String, value: f64) -> Result<()> {
        let previous = self.numbers.insert(key.clone(), value);
        let edits = bindings
            .iter()
            .filter_map(|input| self.numbers.get(&input.key).map(|&value| (input, value)))
            .collect::<Vec<_>>();
        if let Some(markdown) = bindings::apply(&self.source, &edits) {
            self.markdown = Some(markdown);
            Ok(())
        } else {
            self.numbers.remove(&key);
            if let Some(previous) = previous {
                self.numbers.insert(key, previous);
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
        if let Some(cached) = self.live.eval_cache.as_ref()
            && cached.note == note.id
            && cached.view == view.id
            && cached.markdown == markdown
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

    pub(super) fn live_number(&self, key: &str, committed: f64) -> f64 {
        self.live_preview()
            .and_then(|preview| preview.numbers.get(key).copied())
            .unwrap_or(committed)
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

    pub(super) fn change_number(
        &mut self,
        target: NumberTarget,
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
        let bindings = self.live.binding_cache.get(&note.markdown);
        let (binding, slider_id) = match target {
            NumberTarget::Slider { id, label } => {
                (bindings::match_slider(bindings, &id, &label), Some(id))
            }
            NumberTarget::Binding(key) => (bindings.iter().find(|input| input.key == key), None),
        };
        if let Some(binding) = binding {
            let draft = self.live.scenario.as_mut().unwrap_or_else(|| {
                self.live
                    .slider
                    .get_or_insert_with(|| Preview::new(&self.state).unwrap())
            });
            let result = draft.set_number(bindings, binding.key.clone(), value);
            if let Err(error) = result {
                self.status = error.to_string().into();
            } else if slider_id.is_none() && self.live.scenario.is_none() {
                self.finish_slider(window, cx);
            }
        } else if let Some(id) = slider_id {
            let value = ControlValue::Number(value);
            if let Some(preview) = &mut self.live.scenario {
                preview.controls.insert(id, value);
            } else if let Err(error) = self.state.stage_control(id, value) {
                self.status = error.to_string().into();
            }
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
            let range = utf8_to_utf16_offset(&actual, range.start)
                ..utf8_to_utf16_offset(&actual, range.end);
            self.input.update(cx, |input, cx| {
                input.replace_text_in_range(Some(range), replacement, window, cx);
            });
            if self.input.read(cx).value().as_ref() != markdown {
                return Err("The editor did not accept the numeric changes".into());
            }
            self.edit(window, cx);
        }
        Ok(())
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

fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

pub(super) fn step_number(current: f64, delta: f64, source_token: &str) -> Option<f64> {
    if !current.is_finite() || !delta.is_finite() {
        return None;
    }
    let precision = source_token
        .split_once('.')
        .map_or(0, |(_, digits)| digits.len())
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
}
