use super::*;

fn note_row_offset(block: &notes_domain::Block, row: usize) -> usize {
    let row = if matches!(block.kind, notes_domain::BlockKind::Code { .. }) {
        row.saturating_sub(1)
    } else {
        row
    };
    block
        .plain_text()
        .split_inclusive('\n')
        .take(row)
        .map(str::len)
        .sum()
}

impl Editor {
    pub(super) fn jump_to_note_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let projection = self.blocks.doc.to_eval_markdown_with_map();
        if let Some(id) = projection.block_for_line(row)
            && let Some(span) = projection.span_for_block(id)
            && let Some(block) = self.blocks.doc.get(id)
        {
            let offset = note_row_offset(block, row - span.lines.start);
            self.focus_block(id, Some(offset), window, cx);
        }
        self.selection = None;
        self.inspected_annotation = None;
        self.annotations_dirty = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_offsets_skip_the_code_fence_and_preserve_unicode() {
        let doc = notes_domain::BlockDocument::from_markdown("```js\n💡\n3 + 4\n```");
        let code = &doc.blocks[0];
        assert_eq!(note_row_offset(code, 0), 0);
        assert_eq!(note_row_offset(code, 1), 0);
        assert_eq!(note_row_offset(code, 2), "💡\n".len());
    }
}
