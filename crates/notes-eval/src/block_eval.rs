use notes_domain::{
    BlockDocument, BlockId, BlockKind, MarkdownProjection, SourceBinding, parse_inline_markdown,
};

use crate::{
    ChecklistSpan, DocumentEdit, DocumentInput, DocumentModel, TableCellSpan, apply_document_edits,
    normalize_base_key, normalize_key, parse_document,
};

#[derive(Clone, Debug, PartialEq)]
pub enum BindingResolution<'a> {
    Resolved {
        block_id: BlockId,
        input: &'a DocumentInput,
    },
    Ambiguous,
    Missing,
}

#[derive(Clone, Debug)]
pub struct BlockDocumentModel {
    pub projection: MarkdownProjection,
    pub model: DocumentModel,
}

impl BlockDocumentModel {
    pub fn analyze(doc: &BlockDocument) -> Self {
        let projection = doc.to_eval_markdown_with_map();
        let model = parse_document(&projection.markdown);
        Self { projection, model }
    }

    pub fn block_for_input(&self, input: &DocumentInput) -> Option<BlockId> {
        self.projection.block_for_line(input.line)
    }

    pub fn block_for_checklist(&self, item: &ChecklistSpan) -> Option<BlockId> {
        self.projection.block_for_line(item.line)
    }

    pub fn block_for_table_cell(&self, cell: &TableCellSpan) -> Option<BlockId> {
        self.projection.block_for_line(cell.line)
    }

    pub fn resolve_input_binding(
        &self,
        bind: Option<&SourceBinding>,
        id: &str,
        label: &str,
    ) -> BindingResolution<'_> {
        if let Some(SourceBinding::BlockValue { block_id, key }) = bind {
            let Some(span) = self.projection.span_for_block(*block_id) else {
                return BindingResolution::Missing;
            };
            let norm = normalize_key(key);
            let base = normalize_base_key(key);
            let mut in_block = self.model.inputs.iter().filter(|input| {
                span.lines.contains(&input.line)
                    && (input.key == norm || input.base_key == norm || input.base_key == base)
            });
            if let Some(first) = in_block.next() {
                return if in_block.next().is_none() {
                    BindingResolution::Resolved {
                        block_id: *block_id,
                        input: first,
                    }
                } else {
                    BindingResolution::Ambiguous
                };
            }
            return BindingResolution::Missing;
        }

        if let Some(input) = self.model.match_binding(bind, id, label) {
            if let Some(block_id) = self.block_for_input(input) {
                return BindingResolution::Resolved { block_id, input };
            }
            return BindingResolution::Missing;
        }

        let keys = match bind {
            Some(SourceBinding::Key(k)) => vec![normalize_key(k), normalize_base_key(k)],
            _ => vec![
                normalize_key(id),
                normalize_key(label),
                normalize_base_key(id),
                normalize_base_key(label),
            ],
        };
        if keys.iter().any(|k| self.model.blocked_keys.contains(k)) {
            BindingResolution::Ambiguous
        } else {
            BindingResolution::Missing
        }
    }
}

/// Applies `DocumentEdit`s to a `BlockDocument` while preserving every `BlockId`,
/// block color, inline formatting on untouched blocks, and all view blocks.
pub fn apply_edits_to_blocks(doc: &BlockDocument, edits: &[DocumentEdit]) -> Option<BlockDocument> {
    if edits.is_empty() {
        return Some(doc.clone());
    }
    let analyzed = BlockDocumentModel::analyze(doc);
    let updated_md = apply_document_edits(&analyzed.projection.markdown, edits)?;
    let updated_lines: Vec<&str> = updated_md.lines().collect();

    let mut next = doc.clone();
    for span in &analyzed.projection.spans {
        if span.lines.is_empty() {
            continue;
        }
        let Some(old_chunk) = analyzed.projection.markdown.get(span.bytes.clone()) else {
            continue;
        };
        let end = span.lines.end.min(updated_lines.len());
        if span.lines.start >= end {
            continue;
        }
        let new_chunk = updated_lines[span.lines.start..end].join("\n");
        if new_chunk == old_chunk {
            continue;
        }
        let Some(block) = next.get_mut(span.block_id) else {
            continue;
        };
        apply_chunk_to_block(block, &new_chunk);
    }
    Some(next)
}

fn apply_chunk_to_block(block: &mut notes_domain::Block, new_chunk: &str) {
    match &mut block.kind {
        BlockKind::Paragraph { .. } => {
            let plain = notes_domain::runs_plain_text(&parse_inline_markdown(new_chunk));
            block.set_plain_text(&plain);
        }
        BlockKind::Heading { .. } => {
            let trimmed = new_chunk.trim_start_matches('#').trim_start();
            let plain = notes_domain::runs_plain_text(&parse_inline_markdown(trimmed));
            block.set_plain_text(&plain);
        }
        BlockKind::BulletedList { .. } => {
            let trimmed = new_chunk.trim_start_matches([' ', '\t']);
            let body = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .or_else(|| trimmed.strip_prefix("+ "))
                .unwrap_or(trimmed);
            let plain = notes_domain::runs_plain_text(&parse_inline_markdown(body));
            block.set_plain_text(&plain);
        }
        BlockKind::NumberedList { .. } => {
            let trimmed = new_chunk.trim_start_matches([' ', '\t']);
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            let body = trimmed
                .get(digits..)
                .and_then(|rest| rest.strip_prefix(['.', ')']))
                .and_then(|rest| rest.strip_prefix(' '))
                .unwrap_or(trimmed);
            let plain = notes_domain::runs_plain_text(&parse_inline_markdown(body));
            block.set_plain_text(&plain);
        }
        BlockKind::Checklist { checked, .. } => {
            let trimmed = new_chunk.trim_start_matches([' ', '\t']);
            let after_dash = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .unwrap_or(trimmed);
            if let Some(body) = after_dash
                .strip_prefix("[x] ")
                .or_else(|| after_dash.strip_prefix("[X] "))
            {
                *checked = true;
                let plain = notes_domain::runs_plain_text(&parse_inline_markdown(body));
                block.set_plain_text(&plain);
            } else if let Some(body) = after_dash.strip_prefix("[ ] ") {
                *checked = false;
                let plain = notes_domain::runs_plain_text(&parse_inline_markdown(body));
                block.set_plain_text(&plain);
            }
        }
        BlockKind::Callout { .. } => {
            let mut lines = new_chunk.lines().map(|line| {
                let line = line.trim_start();
                line.strip_prefix("> ")
                    .or_else(|| line.strip_prefix('>'))
                    .unwrap_or(line)
            });
            let first = lines.next().unwrap_or_default();
            // Drop the `[!type]` marker from the first line.
            let first = first
                .strip_prefix("[!")
                .and_then(|rest| rest.split_once(']'))
                .map_or(first, |(_, rest)| rest.trim_start());
            let body = std::iter::once(first)
                .chain(lines)
                .collect::<Vec<_>>()
                .join("\n");
            let plain = notes_domain::runs_plain_text(&parse_inline_markdown(&body));
            block.set_plain_text(&plain);
        }
        BlockKind::Quote { .. } => {
            let body = new_chunk
                .lines()
                .map(|line| line.trim_start().strip_prefix("> ").unwrap_or(line))
                .collect::<Vec<_>>()
                .join("\n");
            let plain = notes_domain::runs_plain_text(&parse_inline_markdown(&body));
            block.set_plain_text(&plain);
        }
        BlockKind::Table { headers, rows } => {
            let parsed = BlockDocument::from_markdown(new_chunk);
            if let Some(BlockKind::Table {
                headers: new_h,
                rows: new_r,
            }) = parsed.blocks.into_iter().next().map(|b| b.kind)
            {
                *headers = new_h;
                *rows = new_r;
            }
        }
        BlockKind::Code { .. }
        | BlockKind::Divider
        | BlockKind::View { .. }
        | BlockKind::Image { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notes_domain::{MarkAction, TextColor, ViewSpecId};

    #[test]
    fn moving_source_block_and_view_block_keeps_binding_and_edits_preserve_ids() {
        let mut doc = BlockDocument::from_markdown("# Pizza dough\nServings: 4\nFlour: 500 g");
        let servings_id = doc.blocks[1].id;
        doc.apply_mark(servings_id, 0..8, MarkAction::ToggleBold);
        doc.set_blocks_color(&[servings_id], Some(TextColor::Amber));
        let view_block_id = doc.upsert_view_block(ViewSpecId::from_u128(99), false, None);

        // Move Servings to the end, after the view block
        assert!(doc.move_blocks(&[servings_id], doc.blocks.len()));

        let analyzed = BlockDocumentModel::analyze(&doc);
        let binding = SourceBinding::BlockValue {
            block_id: servings_id,
            key: "servings".into(),
        };
        match analyzed.resolve_input_binding(Some(&binding), "servings", "Servings") {
            BindingResolution::Resolved { block_id, input } => {
                assert_eq!(block_id, servings_id);
                assert_eq!(input.value, 4.0);
            }
            other => panic!("expected resolved binding, got {other:?}"),
        }

        let edited = apply_edits_to_blocks(
            &doc,
            &[DocumentEdit::SetNumber {
                key: "servings".into(),
                value: 9.0,
            }],
        )
        .expect("block edit should succeed");

        // All BlockIds, colors, bold mark, and view block are preserved!
        let updated_servings = edited.get(servings_id).expect("servings block preserved");
        assert_eq!(updated_servings.plain_text(), "Servings: 9");
        assert_eq!(updated_servings.color, Some(TextColor::Amber));
        assert!(updated_servings.runs().unwrap()[0].marks.bold);
        assert!(edited.get(view_block_id).is_some());
    }

    #[test]
    fn deleting_source_block_reports_missing_instead_of_rebinding() {
        let mut doc = BlockDocument::from_markdown("Servings: 4\nBackup: 8");
        let servings_id = doc.blocks[0].id;
        let binding = SourceBinding::BlockValue {
            block_id: servings_id,
            key: "servings".into(),
        };
        doc.remove_blocks(&[servings_id]);
        let analyzed = BlockDocumentModel::analyze(&doc);
        assert_eq!(
            analyzed.resolve_input_binding(Some(&binding), "servings", "Servings"),
            BindingResolution::Missing
        );
    }
}
