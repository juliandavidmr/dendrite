use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
};

use notes_domain::{
    Expr, ExtractionRule, Note, NoteId, Suggestion, TableColumn, ViewPrimitive, ViewSpec,
    ViewSpecId,
};
use serde_json::{Value, json};

use crate::{AiError, AiProvider, AiRequest, AiResponse, TaskCategory, compiler::Ambiguity};

/// Offline demo for compiler requests. Uses deliberately small heuristics and never calls a provider.
pub struct MockAiProvider;

impl AiProvider for MockAiProvider {
    fn complete(&self, request: &AiRequest) -> Result<AiResponse, AiError> {
        let input: Value =
            serde_json::from_str(&request.user_prompt).map_err(|_| AiError::InvalidResponse)?;
        let note: Note =
            serde_json::from_value(input["note"].clone()).map_err(|_| AiError::InvalidResponse)?;
        let intent = input["intent"].as_str().unwrap_or_default();
        let source = input["selection_text"].as_str().unwrap_or(&note.markdown);
        let candidates: Vec<(NoteId, String)> = if input["candidate_notes"].is_null() {
            vec![]
        } else {
            serde_json::from_value(input["candidate_notes"].clone())
                .map_err(|_| AiError::InvalidResponse)?
        };
        let text = format!("{intent}\n{source}").to_lowercase();
        let mentioned =
            |title: &str| !title.trim().is_empty() && text.contains(&title.to_lowercase());
        let result = match request.task {
            TaskCategory::NoteDisambiguation => {
                let ambiguity = candidates.iter().find_map(|(id, title)| {
                    if *id == note.id || !mentioned(title) {
                        return None;
                    }
                    let mut candidate_ids = Vec::new();
                    for (id, candidate) in &candidates {
                        if *id != note.id
                            && candidate.eq_ignore_ascii_case(title)
                            && !candidate_ids.contains(id)
                        {
                            candidate_ids.push(*id);
                        }
                    }
                    (candidate_ids.len() > 1).then(|| Ambiguity {
                        mention: title.clone(),
                        candidate_ids,
                    })
                });
                json!(ambiguity)
            }
            TaskCategory::Suggestion if source.trim().is_empty() => json!([]),
            TaskCategory::Suggestion => {
                let view = demo_view(&note, source, "", &[]);
                json!([Suggestion {
                    id: view.id.0.to_string(),
                    label: view.label.clone(),
                    description: "Create a live view of this note.".into(),
                    source_selection: None,
                    origin_lines: Vec::new(),
                    view,
                }])
            }
            TaskCategory::ViewCompilation => {
                let refs = candidates
                    .iter()
                    .filter(|(id, title)| *id != note.id && mentioned(title))
                    .map(|(id, _)| *id)
                    .fold(Vec::new(), |mut ids, id| {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                        ids
                    });
                json!(demo_view(&note, source, intent, &refs))
            }
            TaskCategory::DriftRecompilation | TaskCategory::ViewRefinement => {
                let mut view: ViewSpec = serde_json::from_value(input["current"].clone())
                    .map_err(|_| AiError::InvalidResponse)?;
                if request.task == TaskCategory::ViewRefinement {
                    let instruction = intent.to_lowercase();
                    if instruction.contains("descending") || instruction.contains("ascending") {
                        match &mut view.primitive {
                            ViewPrimitive::GroupedList { descending, .. }
                            | ViewPrimitive::Table { descending, .. } => {
                                *descending = instruction.contains("descending")
                            }
                            _ => {}
                        }
                    } else if ["group", "table", "total", "checklist"]
                        .iter()
                        .any(|word| instruction.contains(word))
                    {
                        view = demo_view(&note, source, intent, &view.referenced_notes);
                    }
                }
                view.drift_signature = signature(source);
                json!(view)
            }
        };
        Ok(AiResponse {
            text: result.to_string(),
        })
    }
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn signature(source: &str) -> String {
    format!(
        "offline-{:016x}",
        hash(
            source
                .lines()
                .map(|line| line.split_whitespace().count())
                .collect::<Vec<_>>()
        )
    )
}

fn demo_view(note: &Note, source: &str, intent: &str, refs: &[NoteId]) -> ViewSpec {
    let intent_lower = intent.to_lowercase();
    let metric = intent_lower.contains("total")
        || intent_lower.contains("expense")
        || (intent.is_empty()
            && source.lines().any(|line| {
                line.rsplit_once(':')
                    .is_some_and(|(_, amount)| amount.trim().parse::<f64>().is_ok())
            }));
    let checklist = intent_lower.contains("checklist")
        || source
            .lines()
            .any(|line| line.trim_start().starts_with("- ["));
    let grouped =
        intent_lower.contains("group") || source.lines().any(|line| line.contains("PR #"));
    let items = || Expr::Var("items".into());
    let (label, primitive, rule) = if metric {
        (
            "Total",
            ViewPrimitive::Metric {
                label: "Total".into(),
                value: Expr::Sum(Box::new(Expr::Var("numbers".into()))),
                unit: None,
            },
            ExtractionRule::KeyValueNumbers {
                pattern: r"^(.+?):\s*(-?[0-9]+(?:\.[0-9]+)?)\s*$".into(),
                output_var: "numbers".into(),
            },
        )
    } else if checklist {
        (
            "Checklist",
            ViewPrimitive::Checklist { items: items() },
            line_items(r"^\s*-\s+\[([ xX])\]\s+(.+)$", &["checked", "item"]),
        )
    } else if grouped {
        (
            "Grouped list",
            ViewPrimitive::GroupedList {
                group_by: "topic".into(),
                sort_by: Some("item".into()),
                descending: false,
                items: items(),
            },
            line_items(r"^\s*[-*]?\s*(.+?)\s*:\s*(.+)$", &["topic", "item"]),
        )
    } else {
        (
            "Table",
            ViewPrimitive::Table {
                columns: vec![TableColumn {
                    field: "item".into(),
                    label: "Item".into(),
                }],
                rows: items(),
                sort_by: None,
                descending: false,
            },
            line_items(r"^\s*(.+)$", &["item"]),
        )
    };
    let mut extraction_rules = vec![rule];
    extraction_rules.extend(refs.iter().enumerate().map(|(index, id)| {
        ExtractionRule::NoteReference {
            note_id: *id,
            alias: format!("note_{}", index + 1),
        }
    }));
    let fingerprint = (note.id, source, intent);
    ViewSpec {
        id: ViewSpecId::from_u128(
            (u128::from(hash(fingerprint)) << 64) | u128::from(hash((1, fingerprint))),
        ),
        source_note: note.id,
        label: label.into(),
        pinned: false,
        referenced_notes: refs.to_vec(),
        extraction_rules,
        drift_signature: signature(source),
        anchor_line: None,
        anchor_block: None,
        primitive,
        controls_state: BTreeMap::new(),
    }
}

fn line_items(pattern: &str, fields: &[&str]) -> ExtractionRule {
    ExtractionRule::LineItems {
        pattern: pattern.into(),
        fields: fields.iter().map(|field| (*field).into()).collect(),
        output_var: "items".into(),
    }
}
