use std::{collections::BTreeMap, ops::Range};

pub use notes_domain::NoteId;
use notes_domain::{ControlValue, InlineAnnotation, Note, Suggestion, ViewSpec};
use notes_eval::{DriftReport, EvalContext, EvalError, EvalValue, EvaluatedView};
use notes_graph::CycleDiagnostic;
pub use notes_graph::DependencyGraph;

mod snapshot;
pub use snapshot::SnapshotError;

/// Rust entry point for the web core spike, not a browser UI.
pub fn annotate_note(markdown: &str) -> Vec<InlineAnnotation> {
    notes_eval::annotate(markdown)
}

#[derive(Default)]
pub struct DendriteWebEngine {
    notes: BTreeMap<u128, Entry>,
    graph: DependencyGraph,
}

struct Entry {
    note: Note,
    dependencies: Vec<NoteId>,
    annotations: Vec<InlineAnnotation>,
}

impl DendriteWebEngine {
    /// IDs and sync metadata are supplied by the host, including tombstones.
    pub fn upsert_note(&mut self, note: Note) {
        let id = note.id;
        match self.notes.entry(id.0.as_u128()) {
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                if slot.get().note == note {
                    return;
                }
                let entry = slot.get_mut();
                if entry.note.sync.deleted != note.sync.deleted {
                    let dependencies = if note.sync.deleted {
                        &[][..]
                    } else {
                        &entry.dependencies
                    };
                    self.graph
                        .replace_dependencies(id, dependencies.iter().copied());
                }
                entry.note = note;
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Entry {
                    note,
                    dependencies: Vec::new(),
                    annotations: Vec::new(),
                });
            }
        }
        self.graph.mark_dirty(id);
    }

    pub fn note(&self, id: NoteId) -> Option<&Note> {
        self.live_entry(id).map(|entry| &entry.note)
    }

    /// Search the @ picker by case-insensitive title substring, in stable ID order.
    /// The caller chooses the ID when more than one note matches.
    pub fn lookup_titles(&self, query: &str) -> Vec<&Note> {
        let query = query.trim().trim_start_matches('@').trim().to_lowercase();
        self.notes
            .values()
            .map(|entry| &entry.note)
            .filter(|note| !note.sync.deleted && note.title.to_lowercase().contains(&query))
            .collect()
    }

    /// Replace the union of this note's resolved picker and compiled View Spec IDs.
    /// Missing dependencies can arrive later; the graph keeps those edges.
    pub fn set_dependencies(&mut self, id: NoteId, mut dependencies: Vec<NoteId>) -> bool {
        let Some(entry) = self.notes.get_mut(&id.0.as_u128()) else {
            return false;
        };
        dependencies.sort_unstable_by_key(|id| id.0);
        dependencies.dedup();
        if entry.dependencies != dependencies {
            if !entry.note.sync.deleted {
                self.graph
                    .replace_dependencies(id, dependencies.iter().copied());
            }
            entry.dependencies = dependencies;
            self.graph.mark_dirty(id);
        }
        true
    }

    pub fn cycle_diagnostics(&self) -> Vec<CycleDiagnostic> {
        self.graph.detect_cycles()
    }

    /// Process up to `limit` dirty notes, with visible notes and their
    /// prerequisites before unrelated work. Reschedule the rest on an idle tick.
    pub fn recompute(&mut self, visible: &[NoteId], limit: usize) -> Vec<NoteId> {
        if limit == 0 {
            return Vec::new();
        }
        let mut order = self.graph.recompute_order(visible);
        order.truncate(limit);
        for &id in &order {
            let entry = self
                .notes
                .get_mut(&id.0.as_u128())
                .expect("dirty note is stored");
            entry.annotations = if entry.note.sync.deleted {
                Vec::new()
            } else {
                annotate_note(&entry.note.markdown)
            };
            self.graph.mark_clean(id);
        }
        order
    }

    /// Read only a fresh cache entry; dirty annotations may have invalid spans.
    pub fn annotations(&self, id: NoteId) -> Option<&[InlineAnnotation]> {
        if self.graph.is_dirty(id) {
            return None;
        }
        Some(self.live_entry(id)?.annotations.as_slice())
    }

    pub fn suggestions(&self, id: NoteId, selection: Option<Range<usize>>) -> Vec<Suggestion> {
        self.note(id).map_or_else(Vec::new, |note| {
            notes_eval::detect_suggestion_opportunities(id, &note.markdown, selection)
        })
    }

    pub fn evaluate_view(
        &self,
        spec: &ViewSpec,
        controls: BTreeMap<String, ControlValue>,
    ) -> Result<EvaluatedView, EvalError> {
        let source = self
            .note(spec.source_note)
            .ok_or(EvalError::MissingNote(spec.source_note))?;
        self.evaluate_source(spec, &source.markdown, controls)
    }

    /// A selection preview uses the original byte range rather than the whole note.
    pub fn evaluate_suggestion(
        &self,
        suggestion: &Suggestion,
    ) -> Option<Result<EvaluatedView, EvalError>> {
        let spec = &suggestion.view;
        let markdown = &self.note(spec.source_note)?.markdown;
        let source = match &suggestion.source_selection {
            Some(range) => markdown.get(range.clone())?,
            None => markdown,
        };
        Some(self.evaluate_source(spec, source, BTreeMap::new()))
    }

    pub fn detect_drift(&self, spec: &ViewSpec) -> Option<DriftReport> {
        let note = self.note(spec.source_note)?;
        Some(notes_eval::detect_drift(
            &spec.drift_signature,
            &note.markdown,
        ))
    }

    pub fn export_note_markdown(&self, id: NoteId) -> Option<&str> {
        Some(&self.note(id)?.markdown)
    }

    fn live_entry(&self, id: NoteId) -> Option<&Entry> {
        self.notes
            .get(&id.0.as_u128())
            .filter(|entry| !entry.note.sync.deleted)
    }

    fn evaluate_source(
        &self,
        spec: &ViewSpec,
        source: &str,
        controls: BTreeMap<String, ControlValue>,
    ) -> Result<EvaluatedView, EvalError> {
        let mut ctx = EvalContext {
            controls,
            ..Default::default()
        };
        for id in spec
            .referenced_notes
            .iter()
            .copied()
            .chain([spec.source_note])
        {
            let Some(note) = self.note(id) else { continue };
            let selected = id == spec.source_note && source != note.markdown;
            let markdown = if id == spec.source_note {
                source
            } else {
                &note.markdown
            };
            let annotations;
            let current = match self.annotations(id).filter(|_| !selected) {
                Some(cached) => cached,
                None => {
                    annotations = annotate_note(markdown);
                    &annotations
                }
            };
            ctx.note_texts.insert(id, markdown.to_owned());
            ctx.note_vars.insert(id, named_values(markdown, current));
        }
        notes_eval::evaluate_view(spec, &ctx)
    }
}

fn named_values(source: &str, annotations: &[InlineAnnotation]) -> BTreeMap<String, EvalValue> {
    let mut values = BTreeMap::new();
    for annotation in annotations {
        // The evaluator already recognized the assignment. Reuse its span and result.
        let before = &source[..annotation.source_bytes.start];
        let prefix = before.rsplit('\n').next().unwrap_or("").trim_end();
        if let Some(name) = prefix.strip_suffix('=').map(str::trim) {
            if let Some(value) = annotation.value {
                values.insert(name.to_owned(), EvalValue::Number(value));
            } else {
                values.remove(name);
            }
        }
    }
    values
}

#[cfg(test)]
mod tests;
