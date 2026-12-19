use std::{collections::BTreeMap, ops::Range};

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

    pub(super) fn live_evaluated(&self) -> Result<EvaluatedView> {
        match self.live_preview() {
            Some(preview) => self
                .state
                .evaluated_preview(preview.markdown(), preview.controls.clone()),
            None => self.state.evaluated(),
        }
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
            self.finish_slider(window, cx);
            self.live.scenario = Preview::new(&self.state);
            cx.notify();
        }
    }

    pub(super) fn discard_scenario(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.live.scenario = None;
        cx.notify();
    }

    pub(super) fn discard_live_changes(&mut self) {
        self.live.slider = None;
        self.live.scenario = None;
    }

    pub(super) fn change_number(
        &mut self,
        id: Option<String>,
        label: String,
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
        let binding = match &id {
            Some(id) => bindings::match_slider(bindings, id, &label),
            None => bindings.iter().find(|input| input.key == label),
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
            } else if id.is_none() && self.live.scenario.is_none() {
                self.finish_slider(window, cx);
            }
        } else if let Some(id) = id {
            let value = ControlValue::Number(value);
            if let Some(preview) = &mut self.live.scenario {
                preview.controls.insert(id, value);
            } else if let Err(error) = self.state.stage_control(id, value) {
                self.status = error.to_string().into();
            }
        }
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
            let result = self.apply_preview(&preview, window, cx).and_then(|()| {
                for (id, value) in preview.controls {
                    self.state.stage_control(id, value)?;
                }
                self.state.flush_controls()
            });
            report(&mut self.status, result, "What-if changes committed");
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
    number.is_finite().then(|| number.clamp(min, max))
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
