mod replication;

use std::{
    collections::{HashMap, HashSet},
    error::Error,
    ops::Range,
    path::Path,
};

use notes_ai::{AiRouter, CurlTransport, MockProvider, ViewSpecCompiler};
use notes_domain::{
    AiRoutingConfig, CompiledInlineCalc, ControlValue, InlineCalcKind, Note, NoteId,
    ProactiveAnalysis, ProviderConfig, Suggestion, ViewSpec, ViewSpecId,
};
use notes_eval::{
    EvalContext, EvalValue, EvaluatedView, annotate, detect_drift, detect_suggestion_opportunities,
    eval_expr, evaluate_view, extract_vars,
};
use notes_graph::{CycleDiagnostic, DependencyGraph};
use notes_runner::{
    CodeBlock, CodeRunner, ExecutionOutput, ExecutionTrigger, RunnerPolicy, extract_code_blocks,
};
use notes_storage::{NoteCandidate, NoteStore, SqliteNoteStore};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BASH_SETTING: &str = "allow_desktop_bash";
const AI_SETTINGS: &str = "ai_routing";

pub struct Desktop {
    store: SqliteNoteStore,
    pub note: Option<Note>,
    pub view: Option<ViewSpec>,
    pub pinned: Vec<ViewSpec>,
    pub graph: DependencyGraph,
    pub cycles: Vec<CycleDiagnostic>,
    pub settings: AiRoutingConfig,
    pub filters: HashMap<String, String>,
    edges: HashMap<NoteId, HashSet<NoteId>>,
    live_edges: HashMap<NoteId, HashSet<NoteId>>,
    headers: Vec<(NoteId, String, i64)>,
    previews: HashMap<NoteId, String>,
    dirty: bool,
}

pub fn compiler(config: AiRoutingConfig) -> ViewSpecCompiler<AiRouter> {
    ViewSpecCompiler::new(AiRouter::new(config, CurlTransport))
}

impl Desktop {
    pub fn new(store: SqliteNoteStore) -> Result<Self> {
        let settings = store
            .get_setting(AI_SETTINGS)?
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default();
        let stored_notes = store.list_notes()?;
        let mut previews = HashMap::with_capacity(stored_notes.len());
        let headers = stored_notes
            .into_iter()
            .map(|note| {
                previews.insert(note.id, preview_from_markdown(&note.markdown));
                (note.id, note.title, note.sync.modified_at_ms)
            })
            .collect();
        let mut app = Self {
            store,
            settings,
            note: None,
            view: None,
            pinned: vec![],
            graph: DependencyGraph::default(),
            cycles: vec![],
            filters: HashMap::new(),
            edges: HashMap::new(),
            live_edges: HashMap::new(),
            headers,
            previews,
            dirty: false,
        };
        app.load_edges()?;
        if let Some((id, _)) = app.notes("")?.first() {
            app.open(*id)?;
        }
        Ok(app)
    }

    pub fn allow_bash(&self) -> Result<bool> {
        Ok(self.store.get_setting(BASH_SETTING)?.as_deref() == Some("true"))
    }

    pub fn set_allow_bash(&mut self, enabled: bool) -> Result<()> {
        self.store
            .save_setting(BASH_SETTING, if enabled { "true" } else { "false" })?;
        Ok(())
    }

    pub fn code_blocks(&self) -> Vec<CodeBlock> {
        self.note
            .as_ref()
            .map(|note| extract_code_blocks(&note.markdown))
            .unwrap_or_default()
    }

    pub fn run_block(
        &self,
        block: &CodeBlock,
        trigger: ExecutionTrigger,
    ) -> Result<ExecutionOutput> {
        if !self.code_blocks().contains(block) {
            return Err("This code block changed; review it before running".into());
        }
        let policy = RunnerPolicy {
            allow_bash_desktop: self.allow_bash()?,
            ..RunnerPolicy::default()
        };
        Ok(CodeRunner::execute(block, trigger, &policy)?)
    }

    fn load_edges(&mut self) -> Result<()> {
        self.graph = DependencyGraph::default();
        self.edges.clear();
        for edge in self.store.load_all_edges()? {
            self.edges
                .entry(edge.dependent)
                .or_default()
                .insert(edge.dependency);
        }
        self.live_edges = self
            .edges
            .iter()
            .filter(|(note, _)| self.headers.iter().any(|row| row.0 == **note))
            .map(|(&note, dependencies)| {
                (
                    note,
                    dependencies
                        .iter()
                        .filter(|id| self.headers.iter().any(|row| row.0 == **id))
                        .copied()
                        .collect(),
                )
            })
            .collect();
        for (&note, dependencies) in &self.live_edges {
            self.graph
                .replace_dependencies(note, dependencies.iter().copied());
        }
        self.cycles = self.graph.detect_cycles();
        Ok(())
    }

    pub fn notes(&self, query: &str) -> Result<Vec<(NoteId, String)>> {
        let matched = (!query.trim().is_empty())
            .then(|| self.store.search_notes(query, 100))
            .transpose()?
            .map(|hits| hits.into_iter().map(|hit| hit.id).collect::<HashSet<_>>());
        Ok(self
            .headers
            .iter()
            .filter(|(id, _, _)| matched.as_ref().is_none_or(|matched| matched.contains(id)))
            .map(|(id, title, _)| (*id, title.clone()))
            .collect())
    }

    pub fn note_preview(&self, id: NoteId) -> &str {
        self.previews.get(&id).map_or("", String::as_str)
    }

    fn update_header(&mut self, note: &Note) {
        self.headers.retain(|(id, _, _)| *id != note.id);
        let time = note.sync.modified_at_ms;
        let index = self
            .headers
            .partition_point(|(_, _, modified)| *modified > time);
        self.headers
            .insert(index, (note.id, note.title.clone(), time));
        self.previews
            .insert(note.id, preview_from_markdown(&note.markdown));
    }

    pub fn open(&mut self, id: NoteId) -> Result<()> {
        let note = self.store.get(id)?.ok_or("Note no longer exists")?;
        let pinned = self.store.list_pinned_views(id)?;
        self.leave()?;
        self.note = Some(note);
        self.view = pinned.first().cloned();
        self.pinned = pinned;
        self.dirty = false;
        self.graph.mark_clean(id);
        Ok(())
    }

    fn leave(&mut self) -> Result<()> {
        self.dismiss()?;
        self.note = None;
        self.pinned.clear();
        self.dirty = false;
        Ok(())
    }

    pub fn create(&mut self) -> Result<()> {
        let note = self.store.create_note("Untitled", "")?;
        self.update_header(&note);
        self.open(note.id)
    }

    pub fn delete(&mut self) -> Result<()> {
        let id = self.note.as_ref().ok_or("No note selected")?.id;
        self.store.soft_delete_note(id)?;
        self.headers.retain(|row| row.0 != id);
        self.previews.remove(&id);
        self.note = None;
        self.dirty = false;
        self.filters.clear();
        self.view = None;
        self.pinned.clear();
        self.load_edges()?;
        if let Some((id, _)) = self.notes("")?.first() {
            self.open(*id)?;
        }
        Ok(())
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn stage_edit(&mut self, markdown: String) -> Result<()> {
        let note = self.note.as_mut().ok_or("No note selected")?;
        if note.markdown != markdown {
            note.title = title_from_markdown(&markdown);
            note.markdown = markdown;
            if let Some((_, title, _)) = self.headers.iter_mut().find(|(id, _, _)| *id == note.id) {
                *title = note.title.clone();
            }
            self.previews
                .insert(note.id, preview_from_markdown(&note.markdown));
            self.dirty = true;
        }
        Ok(())
    }

    pub fn flush_edit(&mut self) -> Result<bool> {
        if !self.dirty {
            return Ok(false);
        }
        let note = self.note.clone().ok_or("No note selected")?;
        let saved = self.store.upsert_note(&note)?;
        self.update_header(&saved);
        self.note = Some(saved);
        self.dirty = false;
        self.update_edges()?;
        self.graph.mark_dirty(note.id);
        self.graph.mark_clean(note.id);
        Ok(true)
    }

    pub fn edit(&mut self, markdown: String) -> Result<()> {
        self.stage_edit(markdown)?;
        if self.dirty {
            self.flush_edit()?;
        } else {
            let id = self.note.as_ref().ok_or("No note selected")?.id;
            self.update_edges()?;
            self.graph.mark_dirty(id);
            self.graph.mark_clean(id);
        }
        Ok(())
    }

    fn update_edges(&mut self) -> Result<()> {
        let Some(note) = &self.note else {
            return Ok(());
        };
        let mut persisted = HashSet::new();
        for raw in note
            .markdown
            .match_indices("](dendrite:")
            .filter_map(|(offset, marker)| {
                note.markdown[offset + marker.len()..]
                    .split_once(')')
                    .map(|pair| pair.0)
            })
        {
            if let Ok(uuid) = uuid::Uuid::parse_str(raw) {
                persisted.insert(NoteId(uuid));
            }
        }
        persisted.extend(
            self.pinned
                .iter()
                .flat_map(|view| view.referenced_notes.iter().copied()),
        );
        let mut live = persisted.clone();
        live.extend(
            self.view
                .iter()
                .flat_map(|view| view.referenced_notes.iter().copied()),
        );
        let exists = |id: &NoteId| self.headers.iter().any(|row| &row.0 == id);
        persisted.retain(exists);
        live.retain(exists);
        let previous = self.edges.entry(note.id).or_default();
        let changed = *previous != persisted;
        if changed {
            self.store
                .replace_note_edges(note.id, &persisted.iter().copied().collect::<Vec<_>>())?;
            *previous = persisted;
        }
        let previous_live = self.live_edges.entry(note.id).or_default();
        if *previous_live != live {
            self.graph
                .replace_dependencies(note.id, live.iter().copied());
            *previous_live = live;
            self.cycles = self.graph.detect_cycles();
        }
        Ok(())
    }

    pub fn candidates(&self, query: &str) -> Result<Vec<NoteCandidate>> {
        let current = self.note.as_ref().map(|note| note.id);
        Ok(self
            .store
            .find_note_candidates(query, 12)?
            .into_iter()
            .filter(|candidate| Some(candidate.id) != current)
            .collect())
    }

    pub fn intent_candidates(&self, intent: &str) -> Result<Vec<(NoteId, String)>> {
        let mut candidates = Vec::new();
        let note = self.note.as_ref().ok_or("No note selected")?;
        let prose = format!("{} {intent}", note.markdown).to_lowercase();
        for (id, title) in self.notes("")? {
            if id != note.id && title != "Untitled" && prose.contains(&title.to_lowercase()) {
                candidates.push((id, title));
                if candidates.len() == 24 {
                    break;
                }
            }
        }
        Ok(candidates)
    }

    pub fn suggestions(&self, selection: Option<Range<usize>>) -> Vec<Suggestion> {
        let Some(note) = &self.note else {
            return vec![];
        };
        let mut result = detect_suggestion_opportunities(note.id, &note.markdown, None);
        if selection.is_some() {
            let selected = detect_suggestion_opportunities(note.id, &note.markdown, selection);
            result.retain(|suggestion| !selected.iter().any(|other| other.id == suggestion.id));
            result.extend(selected);
        }
        result
    }

    pub fn install(&mut self, mut spec: ViewSpec) -> Result<()> {
        let note = self.note.as_ref().ok_or("No note selected")?;
        if spec.source_note != note.id || spec.label.trim().is_empty() {
            return Err("The View Spec must name this note and have a label".into());
        }
        if self.view.as_ref().is_none_or(|view| view.id != spec.id) {
            self.filters.clear();
        }
        spec.pinned |= self.pinned.iter().any(|pinned| pinned.id == spec.id);
        if spec.pinned {
            self.store.save_pinned_view(&spec)?;
            if let Some(current) = self.pinned.iter_mut().find(|view| view.id == spec.id) {
                *current = spec.clone();
            } else {
                self.pinned.push(spec.clone());
            }
        }
        self.view = Some(spec);
        self.update_edges()
    }

    pub fn pin(&mut self, pinned: bool) -> Result<()> {
        let mut spec = self.view.clone().ok_or("No active Derived View")?;
        if !pinned && spec.pinned {
            self.store.delete_pinned_view(spec.id)?;
            self.pinned.retain(|view| view.id != spec.id);
        }
        spec.pinned = pinned;
        self.install(spec)
    }

    pub fn show_pinned(&mut self, id: ViewSpecId) -> Result<()> {
        self.filters.clear();
        self.view = Some(
            self.pinned
                .iter()
                .find(|spec| spec.id == id)
                .cloned()
                .ok_or("Pinned view no longer exists")?,
        );
        self.update_edges()
    }

    pub fn dismiss(&mut self) -> Result<()> {
        self.view = None;
        self.filters.clear();
        self.update_edges()
    }

    pub fn drift(&self) -> bool {
        self.view
            .as_ref()
            .zip(self.note.as_ref())
            .is_some_and(|(view, note)| detect_drift(&view.drift_signature, &note.markdown).drifted)
    }

    fn evaluate(&self, spec: &ViewSpec) -> Result<EvaluatedView> {
        let note = self.note.as_ref().ok_or("No note selected")?;
        let mut ctx = EvalContext::default();
        ctx.note_texts.insert(note.id, note.markdown.clone());
        for &id in &spec.referenced_notes {
            if let Some(note) = self.store.get(id)? {
                ctx.note_vars
                    .insert(id, extract_vars(&note.markdown, &spec.extraction_rules));
                ctx.note_texts.insert(id, note.markdown);
            }
        }
        if !self.filters.is_empty() {
            let fields = extract_vars(&note.markdown, &spec.extraction_rules);
            for (key, query) in &self.filters {
                if let Some(EvalValue::List(values)) = fields.get(key) {
                    let query = query.to_lowercase();
                    ctx.vars.insert(
                        key.clone(),
                        EvalValue::List(
                            values
                                .iter()
                                .filter(|value| scalar(value).to_lowercase().contains(&query))
                                .cloned()
                                .collect(),
                        ),
                    );
                }
            }
        }
        Ok(evaluate_view(spec, &ctx)?)
    }

    pub fn evaluated(&self) -> Result<EvaluatedView> {
        self.evaluate(self.view.as_ref().ok_or("No active Derived View")?)
    }

    pub fn inspect(&mut self, json: &str) -> Result<()> {
        let current = self.view.as_ref().ok_or("No active Derived View")?;
        let mut spec: ViewSpec = serde_json::from_str(json)?;
        if spec.id != current.id || spec.source_note != current.source_note {
            return Err("The view ID and source note cannot change".into());
        }
        for &id in &spec.referenced_notes {
            if id == current.source_note || self.store.get(id)?.is_none() {
                return Err(
                    "Referenced notes must exist and be distinct from the source note".into(),
                );
            }
        }
        spec.pinned = current.pinned;
        // Use the same strict schema and reference validation as compiled views without calling a provider.
        let spec = ViewSpecCompiler::new(MockProvider(json.to_owned()))
            .recompile_on_drift(&spec, self.note.as_ref().ok_or("No note selected")?)?;
        self.evaluate(&spec)?;
        self.install(spec)
    }

    pub fn control(&mut self, id: String, value: ControlValue) -> Result<()> {
        let mut view = self.view.clone().ok_or("No active Derived View")?;
        view.controls_state.insert(id, value);
        self.install(view)
    }

    pub fn reset_controls(&mut self) -> Result<()> {
        let mut view = self.view.clone().ok_or("No active Derived View")?;
        view.controls_state.clear();
        self.install(view)
    }

    pub fn apply(&mut self) -> Result<()> {
        let spec = self.view.as_ref().ok_or("No active Derived View")?;
        let body = summary(&self.evaluate(spec)?);
        if body.trim().is_empty() {
            return Err("This view has no results to apply".into());
        }
        let note = self.note.as_ref().ok_or("No note selected")?;
        self.edit(format!(
            "{}\n\n## {}\n\n{}\n",
            note.markdown, spec.label, body
        ))
    }

    pub fn export(&self, id: NoteId, path: &Path) -> Result<()> {
        if path.extension().is_none_or(|ext| ext != "md") {
            return Err("The export path must end in .md".into());
        }
        Ok(self.store.export_note_markdown(id, path, false)?)
    }

    pub fn save_ai_cache(
        &mut self,
        note_id: NoteId,
        source_markdown: &str,
        analysis: &ProactiveAnalysis,
    ) -> Result<()> {
        self.store
            .save_ai_cache(note_id, source_markdown, analysis)?;
        Ok(())
    }

    pub fn load_ai_cache(
        &self,
        note_id: NoteId,
        expected_markdown: &str,
    ) -> Result<Option<ProactiveAnalysis>> {
        Ok(self.store.load_ai_cache(note_id, expected_markdown)?)
    }

    pub fn save_settings(&mut self, config: AiRoutingConfig) -> Result<()> {
        for provider in config.routes.values().chain(config.default_provider.iter()) {
            if matches!(
                provider,
                ProviderConfig::CloudByok {
                    inline_api_key: Some(_),
                    ..
                }
            ) {
                return Err("Use an environment variable instead of storing a raw API key".into());
            }
        }
        self.store
            .save_setting(AI_SETTINGS, &serde_json::to_string(&config)?)?;
        self.settings = config;
        Ok(())
    }
}

pub struct AnnotationRow {
    pub line: usize,
    pub anchor_byte: usize,
    pub kind: InlineCalcKind,
    pub expression: String,
    pub display: String,
    pub is_error: bool,
    pub ends_with_equals: bool,
    pub is_ai: bool,
    pub is_loading: bool,
}

fn line_ends_with_prompt(line_text: &str) -> bool {
    line_text.ends_with(':')
        || line_text.ends_with("[ ]")
        || line_text.ends_with("[]")
        || line_text.ends_with('?')
        || line_text.ends_with("___")
}

pub fn annotations(text: &str) -> Vec<AnnotationRow> {
    annotate(text)
        .into_iter()
        .filter_map(|annotation| {
            let end = annotation.source_bytes.end;
            let suffix = text.get(end..)?;
            let line_end = suffix.find('\n').map_or(text.len(), |rel| end + rel);
            let trimmed_end = text.get(..line_end)?.trim_end().len();
            let anchor_byte = trimmed_end.max(end);
            let line_start = text.get(..end)?.rfind('\n').map_or(0, |pos| pos + 1);
            let line_text = text.get(line_start..anchor_byte)?.trim_end();
            let ends_with_equals = text
                .get(end..anchor_byte)
                .is_some_and(|tail| tail.trim_end().ends_with('='))
                || line_ends_with_prompt(line_text);
            Some(AnnotationRow {
                line: annotation.line,
                anchor_byte,
                kind: InlineCalcKind::Equality,
                expression: annotation.expression,
                display: annotation.display,
                is_error: annotation.error.is_some(),
                ends_with_equals,
                is_ai: false,
                is_loading: false,
            })
        })
        .collect()
}

pub fn capture_line_snapshots(
    text: &str,
    ai_calcs: &[CompiledInlineCalc],
) -> HashMap<usize, String> {
    let lines: Vec<&str> = text
        .split_inclusive('\n')
        .map(|raw| raw.trim_end_matches(['\r', '\n']).trim())
        .collect();
    let mut snapshots = HashMap::with_capacity(ai_calcs.len());
    for calc in ai_calcs {
        if let Some(&line_text) = lines.get(calc.line) {
            snapshots.insert(calc.line, line_text.to_owned());
        }
    }
    snapshots
}

pub fn merged_annotations(
    text: &str,
    ai_calcs: &[CompiledInlineCalc],
    snapshots: &HashMap<usize, String>,
    ai_pending: bool,
) -> Vec<AnnotationRow> {
    let mut rows = annotations(text);
    if ai_calcs.is_empty() {
        return rows;
    }
    let mut covered: HashSet<usize> = rows.iter().map(|row| row.line).collect();
    let mut line_spans = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let line_end = offset + raw.trim_end_matches(['\r', '\n']).len();
        line_spans.push((offset, line_end));
        offset += raw.len();
    }
    for calc in ai_calcs {
        if covered.contains(&calc.line)
            || calc.formula.trim().is_empty()
            || calc.display.trim().is_empty()
        {
            continue;
        }
        let Some(&(line_start, line_end)) = line_spans.get(calc.line) else {
            continue;
        };
        let trimmed_line = text[line_start..line_end].trim_end();
        if trimmed_line.is_empty() {
            continue;
        }
        let current_trimmed = trimmed_line.trim();
        let line_changed = snapshots
            .get(&calc.line)
            .is_some_and(|snapshot| snapshot != current_trimmed);
        let (display, is_loading) = if line_changed && calc.extraction_rules.is_empty() {
            if ai_pending {
                ("Updating…".to_owned(), true)
            } else {
                continue;
            }
        } else {
            (
                evaluate_inline_calc(text, calc).unwrap_or_else(|| calc.display.clone()),
                false,
            )
        };
        let anchor_byte = line_start + trimmed_line.len();
        let ends_with_equals = trimmed_line.ends_with('=') || line_ends_with_prompt(trimmed_line);
        covered.insert(calc.line);
        rows.push(AnnotationRow {
            line: calc.line,
            anchor_byte,
            kind: calc.kind,
            expression: calc.formula.clone(),
            display,
            is_error: false,
            ends_with_equals,
            is_ai: true,
            is_loading,
        });
    }
    rows.sort_by_key(|row| row.line);
    rows
}

fn evaluate_inline_calc(text: &str, calc: &CompiledInlineCalc) -> Option<String> {
    let expr = calc.expr.as_ref()?;
    let ctx = EvalContext {
        vars: extract_vars(text, &calc.extraction_rules),
        ..Default::default()
    };
    match eval_expr(expr, &ctx).ok()? {
        EvalValue::Number(n) if n.is_finite() => {
            if calc.value.is_some_and(|orig| (orig - n).abs() <= 1e-9) {
                Some(calc.display.clone())
            } else {
                Some(format_like_display(n, &calc.display))
            }
        }
        EvalValue::Text(s) if !s.trim().is_empty() => Some(s),
        EvalValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn format_like_display(n: f64, template: &str) -> String {
    let n = if n == 0.0 { 0.0 } else { n };
    let negative = n < 0.0;
    let abs = n.abs();
    let num_str = if abs.fract().abs() < 1e-9 && abs < 1e15 {
        format!("{}", abs.round() as i64)
    } else {
        let s = format!("{abs:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };

    let first_digit = template.find(|c: char| c.is_ascii_digit());
    let last_digit = template.rfind(|c: char| c.is_ascii_digit());
    if let (Some(first), Some(last)) = (first_digit, last_digit) {
        let raw_prefix = &template[..first];
        let prefix = raw_prefix.trim_start_matches('-').trim_end_matches('-');
        let suffix = &template[last + 1..];
        if negative {
            format!("-{prefix}{num_str}{suffix}")
        } else {
            format!("{prefix}{num_str}{suffix}")
        }
    } else if negative {
        format!("-{num_str}")
    } else {
        num_str
    }
}

fn title_from_markdown(markdown: &str) -> String {
    markdown
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().trim_start_matches('#').trim())
        .filter(|title| !title.is_empty())
        .unwrap_or("Untitled")
        .chars()
        .take(100)
        .collect()
}

pub(crate) fn preview_from_markdown(markdown: &str) -> String {
    markdown
        .lines()
        .filter(|line| !line.trim().is_empty())
        .nth(1)
        .map(|line| line.trim().trim_start_matches(['#', '-', '*', '>']).trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.chars().take(80).collect())
        .unwrap_or_default()
}

pub fn scalar(value: &EvalValue) -> String {
    match value {
        EvalValue::Null => "—".into(),
        EvalValue::Bool(value) => value.to_string(),
        EvalValue::Number(value) => value.to_string(),
        EvalValue::Text(value) => value.clone(),
        EvalValue::List(items) => items.iter().map(scalar).collect::<Vec<_>>().join(", "),
        EvalValue::Record(fields) => fields
            .iter()
            .map(|(k, v)| format!("{k}: {}", scalar(v)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn summary(view: &EvaluatedView) -> String {
    match view {
        EvaluatedView::Stack { children, .. } => children
            .iter()
            .map(summary)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        EvaluatedView::Metric { label, value, unit } => format!(
            "{label}: {} {}",
            scalar(value),
            unit.as_deref().unwrap_or("")
        )
        .trim_end()
        .into(),
        EvaluatedView::GroupedList { groups } => groups
            .iter()
            .map(|(group, items)| {
                format!(
                    "**{group}**\n{}",
                    items
                        .iter()
                        .map(|item| format!("- {}", scalar(item)))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        EvaluatedView::Table { columns, rows } => {
            let header = columns
                .iter()
                .map(|column| column.label.as_str())
                .collect::<Vec<_>>()
                .join(" | ");
            let divider = vec!["---"; columns.len()].join(" | ");
            let rows = rows
                .iter()
                .map(|row| {
                    format!(
                        "| {} |",
                        row.iter().map(scalar).collect::<Vec<_>>().join(" | ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("| {header} |\n| {divider} |\n{rows}")
        }
        EvaluatedView::Checklist { items } => items
            .iter()
            .map(|item| format!("- [{}] {}", if item.checked { "x" } else { " " }, item.text))
            .collect::<Vec<_>>()
            .join("\n"),
        EvaluatedView::SimpleChart { title, points, .. } => format!(
            "**{title}**\n{}",
            points
                .iter()
                .map(|(name, value)| format!("- {name}: {value}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests;
