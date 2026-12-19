use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, Bounds, Context, EntityInputHandler, Focusable, FontStyle, FontWeight,
    HighlightStyle, KeyDownEvent, MouseButton, Pixels, SharedString, StyledText, UnderlineStyle,
    Window, div, prelude::*, px,
};
use gpui_component::{
    RopeExt as _, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Backspace, Enter, Input, InputState, Paste, Redo, Undo},
    tooltip::Tooltip,
};
use notes_domain::{
    Block, BlockConversion, BlockDocument, BlockId, BlockKind, DocumentHistory, MarkAction,
    TextColor, TextRun, ViewSpecId, split_runs_at,
};
use notes_runner::ExecutionTrigger;

use crate::app_state::AnnotationRow;

use super::{EDITOR_PAD_X, Editor, InputEntity, icons, inline, theme};

#[derive(Clone, Debug)]
pub(super) struct DragBlocks {
    pub ids: Vec<BlockId>,
    pub label: SharedString,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SlashCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub action: SlashAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SlashAction {
    Convert(BlockConversion),
    InsertTable,
    InsertDivider,
    AskLiveView,
}

pub(super) const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        id: "text",
        label: "Text",
        hint: "Plain paragraph",
        action: SlashAction::Convert(BlockConversion::Paragraph),
    },
    SlashCommand {
        id: "h1",
        label: "Heading 1",
        hint: "Large section title",
        action: SlashAction::Convert(BlockConversion::Heading(1)),
    },
    SlashCommand {
        id: "h2",
        label: "Heading 2",
        hint: "Medium section heading",
        action: SlashAction::Convert(BlockConversion::Heading(2)),
    },
    SlashCommand {
        id: "h3",
        label: "Heading 3",
        hint: "Small subsection heading",
        action: SlashAction::Convert(BlockConversion::Heading(3)),
    },
    SlashCommand {
        id: "bullet",
        label: "Bulleted list",
        hint: "Simple bulleted item",
        action: SlashAction::Convert(BlockConversion::BulletedList),
    },
    SlashCommand {
        id: "numbered",
        label: "Numbered list",
        hint: "Ordered list item",
        action: SlashAction::Convert(BlockConversion::NumberedList),
    },
    SlashCommand {
        id: "todo",
        label: "To-do list",
        hint: "Interactive checklist item",
        action: SlashAction::Convert(BlockConversion::Checklist),
    },
    SlashCommand {
        id: "quote",
        label: "Quote",
        hint: "Callout or blockquote",
        action: SlashAction::Convert(BlockConversion::Quote),
    },
    SlashCommand {
        id: "code",
        label: "Code block",
        hint: "Runnable JS or Bash snippet",
        action: SlashAction::Convert(BlockConversion::Code),
    },
    SlashCommand {
        id: "table",
        label: "Table",
        hint: "Structured rows and columns",
        action: SlashAction::InsertTable,
    },
    SlashCommand {
        id: "divider",
        label: "Divider",
        hint: "Visual section separator",
        action: SlashAction::InsertDivider,
    },
    SlashCommand {
        id: "view",
        label: "Live View",
        hint: "Ask Dendrite to build a reactive view",
        action: SlashAction::AskLiveView,
    },
];

#[derive(Clone, Debug)]
pub(super) struct SlashMenuState {
    pub block_id: BlockId,
    pub query: String,
    pub selected: usize,
}

impl SlashMenuState {
    pub fn filtered(&self) -> Vec<SlashCommand> {
        let q = self.query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return SLASH_COMMANDS.to_vec();
        }
        SLASH_COMMANDS
            .iter()
            .copied()
            .filter(|cmd| {
                cmd.label.to_ascii_lowercase().contains(&q)
                    || cmd.id.contains(&q)
                    || cmd.hint.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TableCellTarget {
    pub block_id: BlockId,
    /// `None` edits a header cell; `Some(row_idx)` edits a body row cell.
    pub row: Option<usize>,
    pub col: usize,
}

pub(super) struct BlockEditorState {
    pub doc: BlockDocument,
    pub history: DocumentHistory,
    pub focused_block: Option<BlockId>,
    pub active_input: InputEntity,
    pub table_input: InputEntity,
    pub table_target: Option<TableCellTarget>,
    pub selected_blocks: Vec<BlockId>,
    pub selection_anchor: Option<BlockId>,
    pub slash_menu: Option<SlashMenuState>,
    pub block_menu: Option<BlockId>,
    pub syncing_input: bool,
    typing: Option<(BlockId, Instant)>,
}

impl BlockEditorState {
    pub fn new(window: &mut Window, cx: &mut Context<Editor>) -> Self {
        let active_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .auto_grow(1, 24)
                .placeholder("Type '/' for commands, '@' to link a note…")
        });
        let table_input = cx.new(|cx| InputState::new(window, cx).placeholder("Cell value"));
        Self {
            doc: BlockDocument::empty(),
            history: DocumentHistory::default(),
            focused_block: None,
            active_input,
            table_input,
            table_target: None,
            selected_blocks: Vec::new(),
            selection_anchor: None,
            slash_menu: None,
            block_menu: None,
            syncing_input: false,
            typing: None,
        }
    }

    pub fn load_document(
        &mut self,
        doc: BlockDocument,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.doc = doc;
        self.doc.ensure_non_empty();
        self.history.clear();
        self.typing = None;
        self.selected_blocks.clear();
        self.selection_anchor = None;
        self.slash_menu = None;
        self.block_menu = None;
        self.table_target = None;
        let first_text = self
            .doc
            .blocks
            .iter()
            .find(|b| b.is_text_block() || matches!(b.kind, BlockKind::Code { .. }))
            .map(|b| b.id);
        self.focused_block = first_text;
        let text = first_text
            .and_then(|id| self.doc.get(id))
            .map(|b| b.plain_text())
            .unwrap_or_default();
        self.syncing_input = true;
        self.active_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
        self.syncing_input = false;
    }

    pub fn is_selected(&self, id: BlockId) -> bool {
        self.selected_blocks.contains(&id)
    }

    pub fn ordered_selection(&self) -> Vec<BlockId> {
        self.doc
            .blocks
            .iter()
            .filter_map(|b| self.selected_blocks.contains(&b.id).then_some(b.id))
            .collect()
    }
}

fn line_end_offset(text: &str, line: usize) -> Option<usize> {
    let mut offset = 0;
    for (index, part) in text.split('\n').enumerate() {
        if index == line {
            return Some(offset + part.trim_end().len());
        }
        offset += part.len() + 1;
    }
    None
}

fn executable_for_block(
    rendered: &[notes_runner::CodeBlock],
    stored: &[notes_runner::CodeBlock],
    span: &notes_domain::BlockLineSpan,
) -> Option<(usize, notes_runner::CodeBlock)> {
    let visible = rendered.iter().find(|block| {
        block.source_bytes.start == span.bytes.start
            && (span.bytes.end..=span.bytes.end + 1).contains(&block.source_bytes.end)
    })?;
    // Legacy Markdown need not have the same byte offsets as its block projection.
    stored
        .iter()
        .position(|block| block == visible)
        .map(|index| (index, visible.clone()))
}

fn is_list_block(block: &Block) -> bool {
    matches!(
        block.kind,
        BlockKind::BulletedList { .. }
            | BlockKind::NumberedList { .. }
            | BlockKind::Checklist { .. }
    )
}

fn record_block_typing(
    doc: &BlockDocument,
    history: &mut DocumentHistory,
    typing: &mut Option<(BlockId, Instant)>,
    block: BlockId,
    now: Instant,
) {
    if typing.is_none_or(|(id, last)| {
        id != block || now.duration_since(last) > Duration::from_millis(750)
    }) {
        history.push_before_edit(doc.clone());
    }
    *typing = Some((block, now));
}

type BlockAnnotation = (usize, AnnotationRow);

/// Converts a slice of `TextRun`s into a GPUI `StyledText` with native highlights
/// for bold, italic, underline, strikethrough, inline code, links, and colors.
fn paste_markdown_blocks(
    doc: &mut BlockDocument,
    block_id: BlockId,
    selection: Range<usize>,
    markdown: &str,
    history: &mut DocumentHistory,
) -> Option<(BlockId, usize)> {
    let index = doc.index_of(block_id)?;
    let source = &doc.blocks[index];
    let runs = source.runs()?;
    let mut pasted = BlockDocument::from_markdown(markdown).blocks;
    if pasted
        .iter()
        .all(|block| matches!(block.kind, BlockKind::Paragraph { .. }))
    {
        return None;
    }

    let (prefix, _) = split_runs_at(runs, selection.start);
    let (_, suffix) = split_runs_at(runs, selection.end);
    let suffix_block = if suffix.is_empty() {
        None
    } else {
        let mut block = source.clone();
        if !prefix.is_empty() {
            block.id = BlockId::new();
        }
        *block.runs_mut()? = suffix;
        Some(block)
    };
    if !prefix.is_empty() {
        let mut block = source.clone();
        *block.runs_mut()? = prefix;
        pasted.insert(0, block);
    } else if suffix_block.is_none() {
        pasted[0].id = block_id;
    }

    let last = pasted.last()?;
    let focus = if last.is_text_block() || matches!(last.kind, BlockKind::Code { .. }) {
        (last.id, last.plain_text().len())
    } else if let Some(suffix) = &suffix_block {
        (suffix.id, 0)
    } else {
        let next = Block::paragraph("");
        let id = next.id;
        pasted.push(next);
        (id, 0)
    };
    pasted.extend(suffix_block);
    history.push_before_edit(doc.clone());
    doc.blocks.splice(index..=index, pasted);
    Some(focus)
}

fn styled_text_for_runs(
    runs: &[TextRun],
    block_color: Option<TextColor>,
    placeholder: &str,
    default_bold: bool,
    default_italic: bool,
) -> StyledText {
    let mut full = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let base_color = block_color.map(theme::block_text_color);

    for run in runs {
        let start = full.len();
        full.push_str(&run.text);
        let end = full.len();
        if start == end {
            continue;
        }
        let mut style = HighlightStyle::default();
        let mut has_style = false;

        if run.marks.bold || default_bold {
            style.font_weight = Some(FontWeight::BOLD);
            has_style = true;
        }
        if run.marks.italic || default_italic {
            style.font_style = Some(FontStyle::Italic);
            has_style = true;
        }
        if run.marks.underline {
            style.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            });
            has_style = true;
        }
        if run.marks.strikethrough {
            style.strikethrough = Some(gpui::StrikethroughStyle {
                thickness: px(1.),
                color: None,
            });
            has_style = true;
        }
        if run.marks.code {
            style.background_color = Some(theme::surface_subtle());
            style.color = Some(theme::claude_warm());
            has_style = true;
        } else if run.marks.link.is_some() {
            style.color = Some(theme::link_blue());
            style.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(theme::link_blue()),
                wavy: false,
            });
            has_style = true;
        } else if let Some(color) = run.marks.color {
            style.color = Some(theme::block_text_color(color));
            has_style = true;
        } else if let Some(color) = base_color {
            style.color = Some(color);
            has_style = true;
        }
        if let Some(bg) = run.marks.background {
            style.background_color = Some(theme::block_highlight_bg(bg));
            has_style = true;
        }

        if has_style {
            highlights.push((start..end, style));
        }
    }

    if full.is_empty() {
        let mut style = HighlightStyle::default();
        style.color = Some(theme::ink_subtle());
        return StyledText::new(placeholder.to_owned())
            .with_highlights([(0..placeholder.len(), style)]);
    }

    StyledText::new(full).with_highlights(highlights)
}

/// Checks if the user just typed a Markdown block shortcut prefix (like `# `, `- `, `1. `, `[] `, `> `, ```` ``` ````).
pub(super) fn detect_markdown_shortcut(text: &str) -> Option<(BlockConversion, String)> {
    if let Some(rest) = text.strip_prefix("### ") {
        return Some((BlockConversion::Heading(3), rest.to_owned()));
    }
    if let Some(rest) = text.strip_prefix("## ") {
        return Some((BlockConversion::Heading(2), rest.to_owned()));
    }
    if let Some(rest) = text.strip_prefix("# ") {
        return Some((BlockConversion::Heading(1), rest.to_owned()));
    }
    if let Some(rest) = text
        .strip_prefix("[] ")
        .or_else(|| text.strip_prefix("[ ] "))
        .or_else(|| text.strip_prefix("- [ ] "))
    {
        return Some((BlockConversion::Checklist, rest.to_owned()));
    }
    if let Some(rest) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
        return Some((BlockConversion::BulletedList, rest.to_owned()));
    }
    if let Some(rest) = text.strip_prefix("1. ") {
        return Some((BlockConversion::NumberedList, rest.to_owned()));
    }
    if let Some(rest) = text.strip_prefix("> ") {
        return Some((BlockConversion::Quote, rest.to_owned()));
    }
    if let Some(language) = text
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix(' '))
        && language
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Some((BlockConversion::Code, language.to_owned()));
    }
    None
}

impl Editor {
    pub(super) fn commit_block_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.stage_block_document() {
            self.status = error.to_string().into();
            return;
        }
        self.schedule_save(window, cx);
        self.schedule_drift(window, cx);
        self.schedule_proactive_suggest(window, cx);
        cx.notify();
    }

    pub(super) fn stage_block_document(&mut self) -> super::Result<()> {
        self.state.stage_document(self.blocks.doc.clone())?;
        self.dirty_save = self.state.is_dirty();
        self.discard_live_changes();
        self.annotation_cache = None;
        self.doc_cache = None;
        self.annotations_dirty = true;
        self.inspected_annotation = None;
        self.code_output.clear();
        Ok(())
    }

    pub(super) fn push_block_undo(&mut self) {
        self.blocks.typing = None;
        self.blocks
            .history
            .push_before_edit(self.blocks.doc.clone());
    }

    pub(super) fn undo_blocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blocks.typing = None;
        let current = self.blocks.doc.clone();
        if let Some(prev) = self.blocks.history.undo(current) {
            self.blocks.doc = prev;
            self.blocks.selected_blocks.clear();
            self.blocks.slash_menu = None;
            self.blocks.block_menu = None;
            self.sync_focused_block_input(window, cx);
            self.commit_block_document(window, cx);
            self.status = "Undone".into();
        }
    }

    pub(super) fn redo_blocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blocks.typing = None;
        let current = self.blocks.doc.clone();
        if let Some(next) = self.blocks.history.redo(current) {
            self.blocks.doc = next;
            self.blocks.selected_blocks.clear();
            self.blocks.slash_menu = None;
            self.blocks.block_menu = None;
            self.sync_focused_block_input(window, cx);
            self.commit_block_document(window, cx);
            self.status = "Redone".into();
        }
    }

    pub(super) fn sync_focused_block_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_block_completion();
        let focused = self
            .blocks
            .focused_block
            .filter(|id| {
                self.blocks.doc.get(*id).is_some_and(|block| {
                    block.is_text_block() || matches!(block.kind, BlockKind::Code { .. })
                })
            })
            .or_else(|| {
                self.blocks
                    .doc
                    .blocks
                    .iter()
                    .find(|b| b.is_text_block() || matches!(b.kind, BlockKind::Code { .. }))
                    .map(|b| b.id)
            });
        self.blocks.focused_block = focused;
        let text = focused
            .and_then(|id| self.blocks.doc.get(id))
            .map(|b| b.plain_text())
            .unwrap_or_default();
        self.blocks.syncing_input = true;
        self.blocks.active_input.update(cx, |input, cx| {
            if input.value().as_ref() != text.as_str() {
                input.set_value(text, window, cx);
            }
        });
        self.blocks.syncing_input = false;
    }

    pub(super) fn focus_block(
        &mut self,
        id: BlockId,
        cursor_byte: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.blocks.doc.get(id) else {
            return;
        };
        let text = block.plain_text();
        let editable = block.is_text_block() || matches!(block.kind, BlockKind::Code { .. });
        if self.blocks.focused_block != Some(id) {
            self.blocks.typing = None;
            self.clear_block_completion();
        }
        if !editable {
            self.blocks.focused_block = Some(id);
            self.blocks.selected_blocks = vec![id];
            self.blocks.selection_anchor = Some(id);
            cx.notify();
            return;
        }
        self.annotations_dirty = true;
        let target_offset = cursor_byte.unwrap_or(text.len()).min(text.len());
        if self.blocks.table_target.is_some() {
            self.commit_table_cell(window, cx);
        }
        self.blocks.focused_block = Some(id);
        self.blocks.block_menu = None;
        self.blocks.selected_blocks.clear();
        self.blocks.syncing_input = true;
        self.blocks.active_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            let pos = input.text().offset_to_position(target_offset);
            input.set_cursor_position(pos, window, cx);
            input.focus(window, cx);
        });
        self.blocks.syncing_input = false;
        cx.notify();
    }

    pub(super) fn on_active_block_input_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.blocks.syncing_input {
            return;
        }
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        let new_text = self.blocks.active_input.read(cx).value().to_string();
        // Programmatic set_value queues Change after syncing_input has cleared.
        if self.blocks.doc.get(block_id).is_none_or(|block| {
            (!block.is_text_block() && !matches!(block.kind, BlockKind::Code { .. }))
                || block.plain_text() == new_text
        }) {
            return;
        }

        // Check Divider shortcut (`---`)
        if new_text == "---"
            && self
                .blocks
                .doc
                .get(block_id)
                .is_some_and(|b| matches!(b.kind, BlockKind::Paragraph { .. }))
        {
            self.push_block_undo();
            if let Some(block) = self.blocks.doc.get_mut(block_id) {
                block.kind = BlockKind::Divider;
            }
            let next_id = self
                .blocks
                .doc
                .insert_block_after(Some(block_id), Block::paragraph(""));
            self.blocks.slash_menu = None;
            self.focus_block(next_id, Some(0), window, cx);
            self.commit_block_document(window, cx);
            return;
        }

        // Check Markdown block shortcuts (# , ## , ### , - , 1. , [] , > , ``` )
        if self
            .blocks
            .doc
            .get(block_id)
            .is_some_and(|b| matches!(b.kind, BlockKind::Paragraph { .. }))
            && let Some((conversion, mut rest)) = detect_markdown_shortcut(&new_text)
        {
            self.push_block_undo();
            if let Some(block) = self.blocks.doc.get_mut(block_id) {
                block.convert_to(conversion);
                if let BlockKind::Code { language, .. } = &mut block.kind {
                    *language = std::mem::take(&mut rest);
                }
                block.set_plain_text(&rest);
            }
            self.blocks.slash_menu = None;
            self.blocks.syncing_input = true;
            self.blocks.active_input.update(cx, |input, cx| {
                input.set_value(rest.clone(), window, cx);
                let pos = input.text().offset_to_position(rest.len());
                input.set_cursor_position(pos, window, cx);
            });
            self.blocks.syncing_input = false;
            self.commit_block_document(window, cx);
            return;
        }

        record_block_typing(
            &self.blocks.doc,
            &mut self.blocks.history,
            &mut self.blocks.typing,
            block_id,
            Instant::now(),
        );
        // Update block text preserving marks
        let changed = self
            .blocks
            .doc
            .get_mut(block_id)
            .is_some_and(|block| block.set_plain_text(&new_text));

        // Update slash command menu state
        if let Some(query) = new_text.strip_prefix('/')
            && !query.contains('\n')
            && self
                .blocks
                .doc
                .get(block_id)
                .is_some_and(|b| b.is_text_block())
        {
            let selected = self
                .blocks
                .slash_menu
                .as_ref()
                .filter(|m| m.block_id == block_id)
                .map_or(0, |m| m.selected);
            let mut menu = SlashMenuState {
                block_id,
                query: query.to_owned(),
                selected,
            };
            let count = menu.filtered().len();
            if count == 0 {
                menu.selected = 0;
            } else {
                menu.selected = menu.selected.min(count - 1);
            }
            self.blocks.slash_menu = Some(menu);
        } else {
            self.blocks.slash_menu = None;
        }

        // Update @ note mention autocomplete inside this block
        let cursor = self.blocks.active_input.read(cx).cursor();
        self.update_block_mentions(&new_text, cursor);

        if changed {
            self.commit_block_document(window, cx);
        } else {
            cx.notify();
        }
    }

    fn clear_block_completion(&mut self) {
        self.links = None;
        self.link_range = None;
        self.mention_selected = 0;
        self.blocks.slash_menu = None;
    }

    fn update_block_mentions(&mut self, text: &str, cursor: usize) {
        if let Some(range) = super::mention_at(text, cursor) {
            let query = text.get(range.start + 1..range.end).unwrap_or_default();
            if let Ok(candidates) = self.state.candidates(query) {
                self.links = Some(candidates);
                self.link_range = Some(range);
                self.mention_selected = 0;
            }
        } else {
            self.links = None;
            self.link_range = None;
            self.mention_selected = 0;
        }
    }

    pub(super) fn insert_block_mention(
        &mut self,
        candidate: notes_storage::NoteCandidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(range) = self.link_range.take() else {
            return false;
        };
        self.links = None;
        self.mention_selected = 0;
        let input = self.blocks.active_input.read(cx);
        if super::mention_at(input.value().as_ref(), input.cursor()) != Some(range.clone()) {
            cx.notify();
            return false;
        }
        let replacement = format!("[{}](dendrite:{})", candidate.title, candidate.id.0);
        self.push_block_undo();
        self.blocks.active_input.update(cx, |input, cx| {
            let rope = input.text();
            let u16_range =
                rope.offset_to_offset_utf16(range.start)..rope.offset_to_offset_utf16(range.end);
            input.replace_text_in_range(Some(u16_range), &replacement, window, cx);
        });
        self.on_active_block_input_change(window, cx);
        true
    }

    pub(super) fn execute_slash_command(
        &mut self,
        action: SlashAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.blocks.slash_menu.take() else {
            return;
        };
        let block_id = menu.block_id;
        self.push_block_undo();

        match action {
            SlashAction::Convert(conversion) => {
                if let Some(block) = self.blocks.doc.get_mut(block_id) {
                    block.set_plain_text("");
                    block.convert_to(conversion);
                }
                self.focus_block(block_id, Some(0), window, cx);
            }
            SlashAction::InsertTable => {
                if let Some(block) = self.blocks.doc.get_mut(block_id) {
                    block.kind = BlockKind::Table {
                        headers: vec!["Item".into(), "Value".into()],
                        rows: vec![vec!["".into(), "".into()]],
                    };
                }
                self.blocks.focused_block = Some(block_id);
            }
            SlashAction::InsertDivider => {
                if let Some(block) = self.blocks.doc.get_mut(block_id) {
                    block.kind = BlockKind::Divider;
                }
                let next_id = self
                    .blocks
                    .doc
                    .insert_block_after(Some(block_id), Block::paragraph(""));
                self.focus_block(next_id, Some(0), window, cx);
            }
            SlashAction::AskLiveView => {
                if let Some(block) = self.blocks.doc.get_mut(block_id) {
                    block.set_plain_text("");
                }
                self.views_panel = true;
                self.ask.update(cx, |input, cx| input.focus(window, cx));
            }
        }
        self.commit_block_document(window, cx);
    }

    fn handle_block_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        let Some(markdown) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let selection = self.blocks.active_input.update(cx, |input, cx| {
            let selected = input.selected_text_range(false, window, cx)?.range;
            let rope = input.text();
            Some(
                rope.offset_utf16_to_offset(selected.start)
                    ..rope.offset_utf16_to_offset(selected.end),
            )
        });
        let Some(selection) = selection else {
            return;
        };
        if let Some((focus, cursor)) = paste_markdown_blocks(
            &mut self.blocks.doc,
            block_id,
            selection,
            &markdown,
            &mut self.blocks.history,
        ) {
            window.prevent_default();
            cx.stop_propagation();
            self.blocks.typing = None;
            self.clear_block_completion();
            self.focus_block(focus, Some(cursor), window, cx);
            self.commit_block_document(window, cx);
        }
    }

    pub(super) fn handle_block_enter(
        &mut self,
        event: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.secondary {
            return;
        }
        // 1. Slash menu selection
        if let Some(menu) = &self.blocks.slash_menu {
            let cmds = menu.filtered();
            if let Some(cmd) = cmds.get(menu.selected).copied() {
                window.prevent_default();
                cx.stop_propagation();
                self.execute_slash_command(cmd.action, window, cx);
                return;
            }
        }
        // 2. Mention popover selection
        if let Some(candidate) = self
            .links
            .as_ref()
            .and_then(|links| links.get(self.mention_selected))
            .cloned()
            && self.insert_block_mention(candidate, window, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        // 3. Split text block (Code blocks keep normal Enter newlines)
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        if self
            .blocks
            .doc
            .get(block_id)
            .is_some_and(|b| matches!(b.kind, BlockKind::Code { .. }))
        {
            return;
        }
        let cursor = self.blocks.active_input.read(cx).cursor();
        self.push_block_undo();
        if let Some(next_id) = self.blocks.doc.split_block(block_id, cursor) {
            window.prevent_default();
            cx.stop_propagation();
            self.focus_block(next_id, Some(0), window, cx);
            self.commit_block_document(window, cx);
        }
    }

    pub(super) fn handle_block_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .blocks
            .table_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let cmd = mods.platform || mods.control;

        // Global block undo / redo
        if cmd && key == "z" && !mods.alt {
            cx.stop_propagation();
            if mods.shift {
                self.redo_blocks(window, cx);
            } else {
                self.undo_blocks(window, cx);
            }
            return;
        }

        // Inline formatting shortcuts when editing a text block
        if cmd && !mods.alt && !mods.shift && matches!(key, "b" | "i" | "u" | "e") {
            let action = match key {
                "b" => MarkAction::ToggleBold,
                "i" => MarkAction::ToggleItalic,
                "u" => MarkAction::ToggleUnderline,
                _ => MarkAction::ToggleCode,
            };
            if self.apply_mark_to_active_selection(action, window, cx) {
                cx.stop_propagation();
                return;
            }
        }

        // Duplicate selected or focused block (Cmd+D)
        if cmd && key == "d" && !mods.alt {
            let targets = self.action_target_blocks();
            if !targets.is_empty() {
                cx.stop_propagation();
                self.push_block_undo();
                let new_ids = self.blocks.doc.duplicate_blocks(&targets);
                if let Some(&first) = new_ids.first() {
                    self.blocks.selected_blocks = new_ids;
                    self.blocks.focused_block = Some(first);
                    self.sync_focused_block_input(window, cx);
                }
                self.commit_block_document(window, cx);
                return;
            }
        }

        // Move block(s) up / down (Alt+Shift+Up/Down or Cmd+Shift+Up/Down)
        if (mods.alt || cmd) && mods.shift && matches!(key, "up" | "down") {
            let targets = self.action_target_blocks();
            if !targets.is_empty() {
                cx.stop_propagation();
                let delta = if key == "up" { -1 } else { 1 };
                self.push_block_undo();
                if self.blocks.doc.move_blocks_by(&targets, delta) {
                    self.commit_block_document(window, cx);
                }
                return;
            }
        }

        // Slash menu keyboard navigation
        if let Some(menu) = self.blocks.slash_menu.as_mut() {
            let count = menu.filtered().len();
            if key == "escape" {
                self.blocks.slash_menu = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if count > 0 && matches!(key, "up" | "down") {
                cx.stop_propagation();
                if key == "up" {
                    menu.selected = if menu.selected == 0 {
                        count - 1
                    } else {
                        menu.selected - 1
                    };
                } else {
                    menu.selected = (menu.selected + 1) % count;
                }
                cx.notify();
                return;
            }
        }

        // Escape: close block menu or toggle block-selection mode
        if key == "escape" {
            if self.blocks.block_menu.take().is_some() {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.links.take().is_some() {
                self.link_range = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !self.blocks.selected_blocks.is_empty() {
                self.blocks.selected_blocks.clear();
                self.blocks.selection_anchor = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if let Some(focused) = self.blocks.focused_block {
                self.blocks.selected_blocks = vec![focused];
                self.blocks.selection_anchor = Some(focused);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        // Multi-block selection actions when blocks are selected
        if !self.blocks.selected_blocks.is_empty() {
            if matches!(key, "backspace" | "delete") && !cmd {
                self.delete_selected_blocks(window, cx);
                cx.stop_propagation();
                return;
            }
            if mods.shift && matches!(key, "up" | "down") {
                self.extend_block_selection(if key == "up" { -1 } else { 1 });
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        // Focused text block navigation & editing
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        if !self
            .blocks
            .active_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
        {
            return;
        }

        // Tab / Shift+Tab indents or outdents list/checklist blocks
        if key == "tab" && !cmd {
            let is_list = self.blocks.doc.get(block_id).is_some_and(|b| {
                matches!(
                    b.kind,
                    BlockKind::BulletedList { .. }
                        | BlockKind::NumberedList { .. }
                        | BlockKind::Checklist { .. }
                )
            });
            if is_list {
                cx.stop_propagation();
                let delta = if mods.shift { -1 } else { 1 };
                self.push_block_undo();
                if self.blocks.doc.indent_blocks(&[block_id], delta) {
                    self.commit_block_document(window, cx);
                }
                return;
            }
        }

        // Up / Down arrows cross block boundaries smoothly
        if matches!(key, "up" | "down") && !cmd && !mods.alt && !mods.shift {
            let (at_first, at_last) = {
                let input = self.blocks.active_input.read(cx);
                let rope = input.text();
                let row = rope.offset_to_point(input.cursor()).row;
                let last_row = rope.offset_to_point(rope.len()).row;
                (row == 0, row >= last_row)
            };
            if key == "up" && at_first {
                if let Some(prev_id) = self.adjacent_text_block(block_id, -1) {
                    cx.stop_propagation();
                    self.focus_block(prev_id, None, window, cx);
                    return;
                }
            } else if key == "down" && at_last {
                if let Some(next_id) = self.adjacent_text_block(block_id, 1) {
                    cx.stop_propagation();
                    self.focus_block(next_id, Some(0), window, cx);
                    return;
                }
            }
        }
    }

    fn delete_selected_blocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.blocks.ordered_selection();
        self.push_block_undo();
        self.blocks.doc.remove_blocks(&targets);
        self.blocks.selected_blocks.clear();
        self.blocks.selection_anchor = None;
        self.sync_focused_block_input(window, cx);
        self.commit_block_document(window, cx);
    }

    fn handle_block_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.blocks.selected_blocks.is_empty() {
            self.delete_selected_blocks(window, cx);
            cx.stop_propagation();
            return;
        }

        let Some(id) = self.blocks.focused_block else {
            return;
        };
        if self.blocks.active_input.read(cx).cursor() != 0
            || self.blocks.active_input.update(cx, |input, cx| {
                input
                    .selected_text_range(false, window, cx)
                    .is_some_and(|selection| !selection.range.is_empty())
            })
        {
            return;
        }
        let before = self.blocks.doc.clone();
        if let Some((target, offset)) = self.blocks.doc.merge_with_previous(id) {
            cx.stop_propagation();
            self.blocks.history.push_before_edit(before);
            self.focus_block(target, Some(offset), window, cx);
            self.commit_block_document(window, cx);
        }
    }

    fn adjacent_text_block(&self, id: BlockId, dir: isize) -> Option<BlockId> {
        let idx = self.blocks.doc.index_of(id)?;
        let mut cursor = idx as isize + dir;
        while cursor >= 0 && (cursor as usize) < self.blocks.doc.blocks.len() {
            let candidate = &self.blocks.doc.blocks[cursor as usize];
            if candidate.is_text_block() || matches!(candidate.kind, BlockKind::Code { .. }) {
                return Some(candidate.id);
            }
            cursor += dir;
        }
        None
    }

    fn action_target_blocks(&self) -> Vec<BlockId> {
        if !self.blocks.selected_blocks.is_empty() {
            self.blocks.ordered_selection()
        } else {
            self.blocks.focused_block.into_iter().collect()
        }
    }

    fn extend_block_selection(&mut self, dir: isize) {
        let Some(anchor) = self
            .blocks
            .selection_anchor
            .or_else(|| self.blocks.selected_blocks.first().copied())
            .or(self.blocks.focused_block)
        else {
            return;
        };
        let Some(anchor_idx) = self.blocks.doc.index_of(anchor) else {
            return;
        };
        let current_head = self
            .blocks
            .selected_blocks
            .last()
            .copied()
            .unwrap_or(anchor);
        let head_idx = self.blocks.doc.index_of(current_head).unwrap_or(anchor_idx);
        let next_idx = (head_idx as isize + dir)
            .clamp(0, self.blocks.doc.blocks.len().saturating_sub(1) as isize)
            as usize;
        let (lo, hi) = if anchor_idx <= next_idx {
            (anchor_idx, next_idx)
        } else {
            (next_idx, anchor_idx)
        };
        self.blocks.selection_anchor = Some(anchor);
        self.blocks.selected_blocks = self.blocks.doc.blocks[lo..=hi]
            .iter()
            .map(|b| b.id)
            .collect();
    }

    fn select_block_click(&mut self, id: BlockId, shift: bool, cmd: bool) {
        if shift && let Some(anchor) = self.blocks.selection_anchor {
            if let (Some(a), Some(b)) = (
                self.blocks.doc.index_of(anchor),
                self.blocks.doc.index_of(id),
            ) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                self.blocks.selected_blocks = self.blocks.doc.blocks[lo..=hi]
                    .iter()
                    .map(|blk| blk.id)
                    .collect();
                return;
            }
        }
        if cmd {
            if let Some(pos) = self.blocks.selected_blocks.iter().position(|&x| x == id) {
                self.blocks.selected_blocks.remove(pos);
            } else {
                self.blocks.selected_blocks.push(id);
            }
            self.blocks.selection_anchor = Some(id);
            return;
        }
        self.blocks.selected_blocks = vec![id];
        self.blocks.selection_anchor = Some(id);
    }

    pub(super) fn apply_mark_to_active_selection(
        &mut self,
        action: MarkAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(block_id) = self.blocks.focused_block else {
            return false;
        };
        let byte_range = self.blocks.active_input.update(cx, |input, cx| {
            let sel = input.selected_text_range(false, window, cx)?.range;
            if sel.is_empty() {
                return None;
            }
            let rope = input.text();
            let start = rope.offset_utf16_to_offset(sel.start);
            let end = rope.offset_utf16_to_offset(sel.end);
            (start < end).then_some(start..end)
        });
        let Some(range) = byte_range else {
            return false;
        };
        self.push_block_undo();
        if self.blocks.doc.apply_mark(block_id, range, action) {
            self.commit_block_document(window, cx);
            return true;
        }
        false
    }

    pub(super) fn commit_table_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finish_table_cell(cx) {
            self.commit_block_document(window, cx);
        }
        cx.notify();
    }

    pub(super) fn finish_table_cell(&mut self, cx: &gpui::App) -> bool {
        let Some(target) = self.blocks.table_target.take() else {
            return false;
        };
        let value = self.blocks.table_input.read(cx).value();
        let before = self.blocks.doc.clone();
        let Some(block) = self.blocks.doc.get_mut(target.block_id) else {
            return false;
        };
        let BlockKind::Table { headers, rows } = &mut block.kind else {
            return false;
        };
        let cell = match target.row {
            None => headers.get_mut(target.col),
            Some(row) => rows.get_mut(row).and_then(|row| row.get_mut(target.col)),
        };
        let Some(cell) = cell.filter(|cell| cell.as_str() != value.as_ref()) else {
            return false;
        };
        *cell = value.to_string();
        self.blocks.history.push_before_edit(before);
        true
    }

    /// Synchronizes the active Live View (pinned or ephemeral) as a first-class block
    /// inside `self.blocks.doc` when the view is shown in Embedded mode.
    pub(super) fn sync_view_block_in_doc(&mut self) {
        let mode = self.effective_lens_mode();
        let active_view = self.state.view.clone();

        // Remove stale ephemeral view blocks that no longer match the active view.
        let active_id = active_view.as_ref().map(|v| v.id);
        let show_embedded = matches!(mode, Some(inline::LensMode::Embedded));
        self.blocks.doc.blocks.retain(|block| match block.kind {
            BlockKind::View {
                view_id,
                ephemeral: true,
            } => show_embedded && Some(view_id) == active_id,
            _ => true,
        });

        if show_embedded && let Some(spec) = active_view {
            let ephemeral = !spec.pinned;
            if self.blocks.doc.view_block_id(spec.id).is_none() {
                let after = spec.anchor_block.or_else(|| {
                    let projection = self.blocks.doc.to_eval_markdown_with_map();
                    spec.anchor_line
                        .and_then(|line| projection.block_for_line(line))
                });
                self.blocks.doc.upsert_view_block(spec.id, ephemeral, after);
            } else {
                self.blocks.doc.set_view_pinned(spec.id, spec.pinned);
            }
        }
        self.blocks.doc.ensure_non_empty();
    }

    /// Renders the complete native block editor canvas (toolbar, blocks, drag & drop,
    /// slash menu, selection bar, inline annotations, code runner, and Live View blocks).
    pub(super) fn render_block_editor(
        &mut self,
        editor_width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_view_block_in_doc();

        if self.annotations_dirty {
            self.annotations_dirty = false;
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }

        let projection = self.blocks.doc.to_markdown_with_map();
        let annotations = self
            .annotation_cache
            .as_ref()
            .map(|c| c.rows.iter().map(|r| r.row.clone()).collect::<Vec<_>>())
            .unwrap_or_default();
        let code_blocks = self.state.code_blocks();
        let rendered_code_blocks = notes_runner::extract_code_blocks(&projection.markdown);
        let has_selection_bar = !self.blocks.selected_blocks.is_empty();
        let text_selection_toolbar = self.render_inline_format_toolbar(window, cx);
        let block_selection_toolbar =
            has_selection_bar.then(|| self.render_block_selection_bar(cx));

        let blocks_snapshot: Vec<Block> = self.blocks.doc.blocks.clone();
        let mut numbered_counters: Vec<usize> = vec![0; 8];
        let mut block_elements: Vec<AnyElement> = Vec::with_capacity(blocks_snapshot.len());

        for (index, block) in blocks_snapshot.iter().enumerate() {
            if !matches!(block.kind, BlockKind::NumberedList { .. }) {
                numbered_counters.fill(0);
            }
            let list_number = match &block.kind {
                BlockKind::NumberedList { indent, .. } => {
                    let lvl = (*indent as usize).min(7);
                    numbered_counters[lvl] += 1;
                    for lower in &mut numbered_counters[lvl + 1..] {
                        *lower = 0;
                    }
                    numbered_counters[lvl]
                }
                _ => 0,
            };

            let code_entry = if matches!(block.kind, BlockKind::Code { .. }) {
                projection.span_for_block(block.id).and_then(|span| {
                    executable_for_block(&rendered_code_blocks, &code_blocks, span)
                })
            } else {
                None
            };
            let compact =
                is_list_block(block) && index > 0 && is_list_block(&blocks_snapshot[index - 1]);

            let block_annotations: Vec<_> = projection
                .span_for_block(block.id)
                .map(|span| {
                    annotations
                        .iter()
                        .filter(|row| span.lines.contains(&row.line))
                        .map(|row| (row.line - span.lines.start, row.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            let row_el = self.render_block_row(
                index,
                block,
                list_number,
                code_entry,
                block_annotations,
                compact,
                window,
                cx,
            );
            block_elements.push(row_el);
        }

        let add_bottom_btn = div()
            .id("block-add-bottom")
            .pl(px(52.))
            .py_2()
            .text_xs()
            .text_color(theme::ink_subtle())
            .cursor_pointer()
            .hover(|s| s.text_color(theme::ink_muted()))
            .on_click(cx.listener(|this, _, window, cx| {
                this.push_block_undo();
                let new_id = this
                    .blocks
                    .doc
                    .insert_block_after(None, Block::paragraph(""));
                this.focus_block(new_id, Some(0), window, cx);
                this.commit_block_document(window, cx);
            }))
            .child("+ Click to add a block, or type '/' for commands");

        let slash_popover = self.render_slash_menu(cx);
        let mention_popover = self.render_block_mention_popover(cx);
        let collapsed_or_floating = match self.effective_lens_mode() {
            Some(inline::LensMode::Collapsed) => self.render_collapsed_view(window, cx),
            Some(inline::LensMode::Floating) => self.render_floating_view(
                editor_width,
                (px(EDITOR_PAD_X), px(64.0), px(24.0)),
                window,
                cx,
            ),
            _ => None,
        };
        let suggestion_strip = self.render_suggestion_strip(cx);

        div()
            .id("block-editor-root")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_block_key_down(event, window, cx);
            }))
            .when_some(block_selection_toolbar, |col, bar| col.child(bar))
            .when_some(text_selection_toolbar, |col, bar| col.child(bar))
            .when_some(suggestion_strip, |col, strip| col.child(strip))
            .child(
                div()
                    .id("block-editor-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.writing_scroll)
                    .px(px(EDITOR_PAD_X))
                    .py_4()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .max_w(px(780.))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .children(block_elements)
                            .child(add_bottom_btn),
                    ),
            )
            .when_some(slash_popover, |root, menu| root.child(menu))
            .when_some(mention_popover, |root, pop| root.child(pop))
            .when_some(collapsed_or_floating, |root, view| root.child(view))
            .into_any_element()
    }

    fn render_inline_format_toolbar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let block_id = self.blocks.focused_block?;
        if !self.blocks.doc.get(block_id)?.is_text_block() {
            return None;
        }
        if !self
            .blocks
            .active_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
        {
            return None;
        }
        let has_selection = self.blocks.active_input.update(cx, |input, cx| {
            let sel = input.selected_text_range(false, window, cx)?.range;
            (!sel.is_empty()).then_some(sel)
        })?;
        if has_selection.is_empty() {
            return None;
        }

        let mut bar = div()
            .px(px(EDITOR_PAD_X))
            .py_1p5()
            .bg(theme::surface_elevated())
            .border_b_1()
            .border_color(theme::border_subtle())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for (id, label, action) in [
            ("fmt-bold", "B", MarkAction::ToggleBold),
            ("fmt-italic", "I", MarkAction::ToggleItalic),
            ("fmt-underline", "U", MarkAction::ToggleUnderline),
            ("fmt-strike", "S", MarkAction::ToggleStrikethrough),
            ("fmt-code", "<>", MarkAction::ToggleCode),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_mark_to_active_selection(action.clone(), window, cx);
                    })),
            );
        }

        bar = bar.child(div().w(px(1.)).h(px(14.)).bg(theme::border_subtle()).mx_1());

        for color in TextColor::ALL {
            let swatch_color = theme::block_text_color(color);
            bar = bar.child(
                div()
                    .id(("fmt-color", color as usize))
                    .size(px(18.))
                    .rounded(px(theme::RADIUS_PILL))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(theme::sidebar_hover()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let target = (color != TextColor::Default).then_some(color);
                        this.apply_mark_to_active_selection(
                            MarkAction::SetColor(target),
                            window,
                            cx,
                        );
                    }))
                    .child(div().size(px(10.)).rounded_full().bg(swatch_color)),
            );
        }

        bar = bar.child(div().w(px(1.)).h(px(14.)).bg(theme::border_subtle()).mx_1());

        for (id, label, conv) in [
            ("fmt-h1", "H1", BlockConversion::Heading(1)),
            ("fmt-h2", "H2", BlockConversion::Heading(2)),
            ("fmt-todo", "To-do", BlockConversion::Checklist),
            ("fmt-quote", "Quote", BlockConversion::Quote),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        if this.blocks.doc.convert_blocks(&[block_id], conv) {
                            this.commit_block_document(window, cx);
                        }
                    })),
            );
        }

        Some(bar.into_any_element())
    }

    fn render_block_selection_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.blocks.selected_blocks.len();
        let label = if count == 1 {
            "1 block selected".to_owned()
        } else {
            format!("{count} blocks selected")
        };

        let mut bar = div()
            .px(px(EDITOR_PAD_X))
            .py_1p5()
            .bg(theme::tint_warm())
            .border_b_1()
            .border_color(theme::tint_warm_border())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(theme::claude_warm())
                    .mr_1()
                    .child(label),
            );

        for (id, text, conv) in [
            ("sel-p", "Text", BlockConversion::Paragraph),
            ("sel-h1", "H1", BlockConversion::Heading(1)),
            ("sel-h2", "H2", BlockConversion::Heading(2)),
            ("sel-ul", "Bullet", BlockConversion::BulletedList),
            ("sel-ol", "Numbered", BlockConversion::NumberedList),
            ("sel-todo", "To-do", BlockConversion::Checklist),
            ("sel-quote", "Quote", BlockConversion::Quote),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(text)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let targets = this.blocks.ordered_selection();
                        this.push_block_undo();
                        if this.blocks.doc.convert_blocks(&targets, conv) {
                            this.commit_block_document(window, cx);
                        }
                    })),
            );
        }

        bar = bar
            .child(
                div()
                    .w(px(1.))
                    .h(px(14.))
                    .bg(theme::tint_warm_border())
                    .mx_1(),
            )
            .child(
                Button::new("sel-up")
                    .label("Move up")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let targets = this.blocks.ordered_selection();
                        this.push_block_undo();
                        if this.blocks.doc.move_blocks_by(&targets, -1) {
                            this.commit_block_document(window, cx);
                        }
                    })),
            )
            .child(
                Button::new("sel-down")
                    .label("Move down")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let targets = this.blocks.ordered_selection();
                        this.push_block_undo();
                        if this.blocks.doc.move_blocks_by(&targets, 1) {
                            this.commit_block_document(window, cx);
                        }
                    })),
            )
            .child(
                Button::new("sel-dup")
                    .label("Duplicate")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let targets = this.blocks.ordered_selection();
                        this.push_block_undo();
                        let next = this.blocks.doc.duplicate_blocks(&targets);
                        if !next.is_empty() {
                            this.blocks.selected_blocks = next;
                            this.commit_block_document(window, cx);
                        }
                    })),
            )
            .child(
                Button::new("sel-del")
                    .label("Delete")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let targets = this.blocks.ordered_selection();
                        this.push_block_undo();
                        this.blocks.doc.remove_blocks(&targets);
                        this.blocks.selected_blocks.clear();
                        this.blocks.selection_anchor = None;
                        this.sync_focused_block_input(window, cx);
                        this.commit_block_document(window, cx);
                    })),
            )
            .child(
                Button::new("sel-clear")
                    .label("Done")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.blocks.selected_blocks.clear();
                        this.blocks.selection_anchor = None;
                        cx.notify();
                    })),
            );

        bar.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_block_row(
        &mut self,
        index: usize,
        block: &Block,
        list_number: usize,
        code_entry: Option<(usize, notes_runner::CodeBlock)>,
        annotations: Vec<BlockAnnotation>,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let block_id = block.id;
        let is_focused = self.blocks.focused_block == Some(block_id);
        let is_selected = self.blocks.is_selected(block_id);
        let show_menu = self.blocks.block_menu == Some(block_id);
        let is_editing = is_focused
            && self
                .blocks
                .active_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let show_controls = is_editing || is_selected || show_menu;

        let drag_ids = if is_selected {
            self.blocks.ordered_selection()
        } else {
            vec![block_id]
        };
        let drag_label: SharedString = if drag_ids.len() > 1 {
            format!("Move {} blocks", drag_ids.len()).into()
        } else {
            let preview = block.plain_text();
            let short: String = preview.chars().take(28).collect();
            if short.is_empty() {
                "Move block".into()
            } else {
                short.into()
            }
        };
        let drag_payload = DragBlocks {
            ids: drag_ids,
            label: drag_label.clone(),
        };

        let gutter = div()
            .w(px(44.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_0p5()
            .pt_0p5()
            .child(
                div()
                    .id(("block-add", index))
                    .size(px(20.))
                    .rounded(px(theme::RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(if show_controls { 0.9 } else { 0. })
                    .group_hover("block-row", |s| s.opacity(0.9))
                    .hover(|s| s.opacity(1.0).bg(theme::sidebar_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        let new_id = this
                            .blocks
                            .doc
                            .insert_block_after(Some(block_id), Block::paragraph("/"));
                        this.focus_block(new_id, Some(1), window, cx);
                        this.blocks.slash_menu = Some(SlashMenuState {
                            block_id: new_id,
                            query: String::new(),
                            selected: 0,
                        });
                        this.commit_block_document(window, cx);
                    }))
                    .child(icons::icon_sized(icons::PLUS, 12.0, theme::ink_muted())),
            )
            .child(
                div()
                    .id(("block-handle", index))
                    .size(px(20.))
                    .rounded(px(theme::RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_grab()
                    .opacity(if show_controls { 0.9 } else { 0. })
                    .group_hover("block-row", |s| s.opacity(0.9))
                    .hover(|s| s.opacity(1.0).bg(theme::sidebar_hover()))
                    .on_drag(drag_payload, move |drag, _, _, cx| {
                        let label = drag.label.clone();
                        cx.new(move |_| DragPreview { label })
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            let shift = event.modifiers.shift;
                            let cmd = event.modifiers.platform || event.modifiers.control;
                            this.select_block_click(block_id, shift, cmd);
                            if !shift && !cmd {
                                this.blocks.block_menu = if this.blocks.block_menu == Some(block_id)
                                {
                                    None
                                } else {
                                    Some(block_id)
                                };
                            }
                            cx.notify();
                        }),
                    )
                    .child(icons::icon_sized(
                        icons::GRIP_VERTICAL,
                        13.0,
                        theme::ink_muted(),
                    )),
            );

        let text_annotations = if block.is_text_block() {
            annotations.as_slice()
        } else {
            &[]
        };
        let content = self.render_block_body(
            index,
            block,
            list_number,
            is_editing,
            code_entry,
            text_annotations,
            window,
            cx,
        );
        let remaining_pills = (!block.is_text_block() && !annotations.is_empty()).then(|| {
            div().flex().flex_wrap().gap_1().children(
                annotations
                    .iter()
                    .map(|(_, row)| self.render_calculation_pill(row, cx)),
            )
        });

        let block_context_bar = show_menu.then(|| self.render_block_action_menu(block_id, cx));

        div()
            .id(block_id.0)
            .group("block-row")
            .w_full()
            .min_w_0()
            .when(index > 0 && !compact, |row| row.mt_1())
            .rounded(px(theme::RADIUS_MD))
            .px_1()
            .py_0p5()
            .when(is_selected, |row| row.bg(theme::block_selection_bg()))
            .drag_over::<DragBlocks>(|style, _, _, _| {
                style
                    .border_t_2()
                    .border_color(theme::drop_target_border())
                    .bg(theme::drop_target_bg())
            })
            .on_drop(cx.listener(move |this, drag: &DragBlocks, window, cx| {
                this.push_block_undo();
                if this.blocks.doc.move_blocks(&drag.ids, index) {
                    this.commit_block_document(window, cx);
                }
            }))
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap_1()
                    .child(gutter)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(content)
                            .when_some(remaining_pills, |column, pills| column.child(pills)),
                    ),
            )
            .when_some(block_context_bar, |row, menu| row.child(menu))
            .into_any_element()
    }

    fn render_calculation_pill(&self, row: &AnnotationRow, cx: &mut Context<Self>) -> AnyElement {
        let line = row.line;
        let label = super::format_annotation_label(
            row.kind,
            &row.display,
            row.ends_with_equals,
            row.is_loading,
        );
        let expression = SharedString::from(row.expression.clone());
        let tooltip = expression.clone();
        let is_inspected = self.inspected_annotation == Some(line);
        let show_expression =
            !row.is_loading && !expression.is_empty() && (row.is_ai || is_inspected);
        let is_loading = row.is_loading;
        div()
            .id(("block-ann", line))
            .flex()
            .items_center()
            .gap_1()
            .max_w_full()
            .px_2()
            .py_0p5()
            .rounded(px(theme::RADIUS_PILL))
            .bg(if row.is_error {
                theme::tint_danger()
            } else {
                theme::tint_warm()
            })
            .text_xs()
            .font_medium()
            .text_color(if row.is_error {
                theme::danger()
            } else {
                theme::claude_warm()
            })
            .when(!is_loading, |pill| {
                pill.cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.inspected_annotation =
                            (this.inspected_annotation != Some(line)).then_some(line);
                        cx.notify();
                    }))
            })
            .when(show_expression, |pill| {
                pill.child(
                    div()
                        .min_w_0()
                        .max_w(px(if is_inspected { 360. } else { 190. }))
                        .truncate()
                        .font_normal()
                        .child(expression),
                )
            })
            .child(div().flex_shrink_0().child(label))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_annotated_runs(
        &self,
        runs: &[TextRun],
        color: Option<TextColor>,
        placeholder: &str,
        bold: bool,
        italic: bool,
        annotations: &[BlockAnnotation],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if annotations.is_empty() {
            return styled_text_for_runs(runs, color, placeholder, bold, italic).into_any_element();
        }

        let mut lines = vec![Vec::new()];
        for run in runs {
            for (index, text) in run.text.split('\n').enumerate() {
                if index > 0 {
                    lines.push(Vec::new());
                }
                if !text.is_empty() {
                    lines.last_mut().unwrap().push(TextRun {
                        text: text.to_owned(),
                        marks: run.marks.clone(),
                    });
                }
            }
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(lines.iter().enumerate().map(|(index, line)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .child(styled_text_for_runs(line, color, " ", bold, italic)),
                    )
                    .children(
                        annotations
                            .iter()
                            .filter(|(local_line, _)| *local_line == index)
                            .map(|(_, row)| self.render_calculation_pill(row, cx)),
                    )
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_block_body(
        &mut self,
        index: usize,
        block: &Block,
        list_number: usize,
        is_focused: bool,
        code_entry: Option<(usize, notes_runner::CodeBlock)>,
        annotations: &[BlockAnnotation],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let block_id = block.id;
        let indent_px = px(block.indent() as f32 * 22.0);
        let text_color = block.color.map_or_else(theme::ink, theme::block_text_color);

        match &block.kind {
            BlockKind::Paragraph { runs } => {
                if is_focused {
                    self.render_active_text_input(
                        px(15.0),
                        px(23.0),
                        false,
                        false,
                        text_color,
                        annotations,
                        window,
                        cx,
                    )
                } else {
                    div()
                        .id(("blk-p", index))
                        .w_full()
                        .min_h(px(23.))
                        .py_1()
                        .text_size(px(15.0))
                        .line_height(px(23.0))
                        .text_color(text_color)
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_block(block_id, None, window, cx);
                        }))
                        .child(self.render_annotated_runs(
                            runs,
                            block.color,
                            " ",
                            false,
                            false,
                            annotations,
                            cx,
                        ))
                        .into_any_element()
                }
            }
            BlockKind::Heading { level, runs } => {
                let (size, lh) = match level {
                    1 => (px(26.0), px(34.0)),
                    2 => (px(20.0), px(28.0)),
                    _ => (px(16.5), px(24.0)),
                };
                if is_focused {
                    self.render_active_text_input(
                        size,
                        lh,
                        true,
                        false,
                        text_color,
                        annotations,
                        window,
                        cx,
                    )
                } else {
                    div()
                        .id(("blk-h", index))
                        .w_full()
                        .pt(if *level == 1 { px(8.0) } else { px(4.0) })
                        .pb_1()
                        .text_size(size)
                        .line_height(lh)
                        .font_weight(FontWeight::BOLD)
                        .text_color(text_color)
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_block(block_id, None, window, cx);
                        }))
                        .child(self.render_annotated_runs(
                            runs,
                            block.color,
                            match level {
                                1 => "Heading 1",
                                2 => "Heading 2",
                                _ => "Heading 3",
                            },
                            true,
                            false,
                            annotations,
                            cx,
                        ))
                        .into_any_element()
                }
            }
            BlockKind::BulletedList { runs, .. } => {
                let body = if is_focused {
                    self.render_active_text_input(
                        px(15.0),
                        px(23.0),
                        false,
                        false,
                        text_color,
                        annotations,
                        window,
                        cx,
                    )
                } else {
                    div()
                        .id(("blk-ul", index))
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(15.0))
                        .line_height(px(23.0))
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_block(block_id, None, window, cx);
                        }))
                        .child(self.render_annotated_runs(
                            runs,
                            block.color,
                            "List item",
                            false,
                            false,
                            annotations,
                            cx,
                        ))
                        .into_any_element()
                };
                div()
                    .w_full()
                    .min_w_0()
                    .pl(indent_px)
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .line_height(px(23.))
                            .text_size(px(15.0))
                            .text_color(theme::ink_muted())
                            .child("•"),
                    )
                    .child(div().flex_1().min_w_0().max_w_full().child(body))
                    .into_any_element()
            }
            BlockKind::NumberedList { runs, .. } => {
                let body = if is_focused {
                    self.render_active_text_input(
                        px(15.0),
                        px(23.0),
                        false,
                        false,
                        text_color,
                        annotations,
                        window,
                        cx,
                    )
                } else {
                    div()
                        .id(("blk-ol", index))
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(15.0))
                        .line_height(px(23.0))
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_block(block_id, None, window, cx);
                        }))
                        .child(self.render_annotated_runs(
                            runs,
                            block.color,
                            "List item",
                            false,
                            false,
                            annotations,
                            cx,
                        ))
                        .into_any_element()
                };
                div()
                    .w_full()
                    .min_w_0()
                    .pl(indent_px)
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .min_w(px(18.))
                            .flex_shrink_0()
                            .line_height(px(23.))
                            .text_size(px(14.0))
                            .text_color(theme::ink_muted())
                            .child(format!("{list_number}.")),
                    )
                    .child(div().flex_1().min_w_0().max_w_full().child(body))
                    .into_any_element()
            }
            BlockKind::Checklist { checked, runs, .. } => {
                let is_checked = *checked;
                let body = if is_focused {
                    self.render_active_text_input(
                        px(15.0),
                        px(23.0),
                        false,
                        false,
                        text_color,
                        annotations,
                        window,
                        cx,
                    )
                } else {
                    div()
                        .id(("blk-todo", index))
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(15.0))
                        .line_height(px(23.0))
                        .when(is_checked, |d| d.opacity(0.55))
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_block(block_id, None, window, cx);
                        }))
                        .child(self.render_annotated_runs(
                            runs,
                            block.color,
                            "To-do",
                            false,
                            false,
                            annotations,
                            cx,
                        ))
                        .into_any_element()
                };
                div()
                    .w_full()
                    .min_w_0()
                    .pl(indent_px)
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .pt_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Checkbox::new(("blk-check", index))
                                    .checked(is_checked)
                                    .on_click(cx.listener(
                                        move |this, next_checked: &bool, window, cx| {
                                            this.push_block_undo();
                                            if this
                                                .blocks
                                                .doc
                                                .toggle_checklist(block_id, Some(*next_checked))
                                            {
                                                this.commit_block_document(window, cx);
                                            }
                                        },
                                    )),
                            ),
                    )
                    .child(div().flex_1().min_w_0().max_w_full().child(body))
                    .into_any_element()
            }
            BlockKind::Quote { runs } => {
                let body = if is_focused {
                    self.render_active_text_input(
                        px(15.0),
                        px(23.0),
                        false,
                        true,
                        theme::ink_secondary(),
                        annotations,
                        window,
                        cx,
                    )
                } else {
                    div()
                        .id(("blk-quote", index))
                        .w_full()
                        .py_0p5()
                        .text_size(px(15.0))
                        .line_height(px(23.0))
                        .text_color(theme::ink_secondary())
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_block(block_id, None, window, cx);
                        }))
                        .child(self.render_annotated_runs(
                            runs,
                            block.color,
                            "Quote",
                            false,
                            true,
                            annotations,
                            cx,
                        ))
                        .into_any_element()
                };
                div()
                    .pl_3()
                    .py_0p5()
                    .border_l_3()
                    .border_color(theme::claude_warm())
                    .child(body)
                    .into_any_element()
            }
            BlockKind::Code { language, code } => {
                let lang_label = if language.trim().is_empty() {
                    "code".to_owned()
                } else {
                    language.clone()
                };
                let offer_language = code_entry.is_none()
                    && !matches!(
                        language.split_whitespace().next(),
                        Some("js" | "javascript" | "sh" | "bash")
                    );
                let run_hint = if offer_language {
                    Some("Choose a language to run this block")
                } else if code_entry.is_none() {
                    Some("No runnable source matches this block")
                } else {
                    None
                };
                let note_id = self.state.note.as_ref().map(|note| note.id);
                let run_btn = code_entry.as_ref().map(|(ci, cb)| {
                    let ci = *ci;
                    let cb = cb.clone();
                    Button::new(("blk-run", index))
                        .label("Run")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.state.note.as_ref().map(|note| note.id) != note_id {
                                return;
                            }
                            match this.state.run_block(&cb, ExecutionTrigger::ManualUserClick) {
                                Ok(out) => {
                                    let text = if out.stderr.is_empty() {
                                        out.stdout
                                    } else {
                                        format!("{}\n{}", out.stdout, out.stderr)
                                    };
                                    this.code_output.insert(ci, (true, text.into()));
                                }
                                Err(err) => {
                                    this.code_output.insert(ci, (false, err.to_string().into()));
                                }
                            }
                            cx.notify();
                        }))
                });
                let output = code_entry
                    .as_ref()
                    .and_then(|(ci, _)| self.code_output.get(ci).cloned());

                div()
                    .w_full()
                    .my_1()
                    .rounded(px(theme::RADIUS_MD))
                    .bg(theme::surface_subtle())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .p_2p5()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(SharedString::from(theme::FONT_MONO))
                                    .text_color(theme::ink_muted())
                                    .child(lang_label),
                            )
                            .when_some(run_btn, |hdr, btn| hdr.child(btn)),
                    )
                    .when_some(run_hint, |card, hint| {
                        card.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(theme::ink_muted())
                                .child(hint)
                                .when(offer_language, |controls| {
                                    controls.children([("javascript", "JavaScript"), ("bash", "Bash")].map(
                                        |(language, label)| {
                                            Button::new((label, index))
                                                .label(label)
                                                .ghost()
                                                .xsmall()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if !this.blocks.doc.get(block_id).is_some_and(|block| {
                                                        matches!(&block.kind, BlockKind::Code { language: current, .. } if current != language)
                                                    }) {
                                                        return;
                                                    }
                                                    this.push_block_undo();
                                                    if let Some(block) = this.blocks.doc.get_mut(block_id)
                                                        && let BlockKind::Code { language: current, .. } = &mut block.kind
                                                    {
                                                        *current = language.to_owned();
                                                        this.commit_block_document(window, cx);
                                                    }
                                                }))
                                        },
                                    ))
                                }),
                        )
                    })
                    .child(if is_focused {
                        div()
                            .font_family(SharedString::from(theme::FONT_MONO))
                            .child(self.render_active_text_input(
                                px(13.0),
                                px(20.0),
                                false,
                                false,
                                theme::ink(),
                                &[],
                                window,
                                cx,
                            ))
                            .into_any_element()
                    } else {
                        div()
                            .id(("blk-code", index))
                            .w_full()
                            .font_family(SharedString::from(theme::FONT_MONO))
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(theme::ink())
                            .cursor_text()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_block(block_id, None, window, cx);
                            }))
                            .child(if code.is_empty() {
                                "// Write code…".to_owned()
                            } else {
                                code.clone()
                            })
                            .into_any_element()
                    })
                    .when_some(output, |card, (ok, text)| {
                        card.child(
                            div()
                                .pt_1p5()
                                .border_t_1()
                                .border_color(theme::border_subtle())
                                .font_family(SharedString::from(theme::FONT_MONO))
                                .text_xs()
                                .text_color(if ok {
                                    theme::ink_secondary()
                                } else {
                                    theme::danger()
                                })
                                .child(text),
                        )
                    })
                    .into_any_element()
            }
            BlockKind::Divider => div()
                .id(("blk-div", index))
                .w_full()
                .py_3()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_block_click(block_id, false, false);
                    cx.notify();
                }))
                .child(div().w_full().h(px(1.)).bg(theme::border_strong()))
                .into_any_element(),
            BlockKind::Table { headers, rows } => {
                self.render_table_block(index, block_id, headers, rows, cx)
            }
            BlockKind::View { view_id, ephemeral } => {
                self.render_view_block(index, block_id, *view_id, *ephemeral, window, cx)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_active_text_input(
        &self,
        font_size: Pixels,
        line_height: Pixels,
        bold: bool,
        italic: bool,
        text_color: gpui::Hsla,
        annotations: &[BlockAnnotation],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let positions = if annotations.is_empty() {
            Vec::new()
        } else {
            self.blocks.active_input.update(cx, |input, cx| {
                let text = input.value();
                annotations
                    .iter()
                    .filter_map(|(line, row)| {
                        let byte = line_end_offset(text.as_ref(), *line)?;
                        let utf16 = input.text().offset_to_offset_utf16(byte);
                        let bounds =
                            input.bounds_for_range(utf16..utf16, Bounds::default(), window, cx)?;
                        (bounds.origin.x > px(0.) && bounds.origin.y >= px(0.))
                            .then_some((bounds, row))
                    })
                    .collect()
            })
        };
        div()
            .w_full()
            .relative()
            .text_size(font_size)
            .text_color(text_color)
            .when(bold, |d| d.font_weight(FontWeight::BOLD))
            .when(italic, |d| d.italic())
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                this.handle_block_paste(window, cx);
            }))
            .capture_action(cx.listener(|this, event: &Enter, window, cx| {
                this.handle_block_enter(event, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                this.handle_block_backspace(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Undo, window, cx| {
                cx.stop_propagation();
                this.undo_blocks(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Redo, window, cx| {
                cx.stop_propagation();
                this.redo_blocks(window, cx);
            }))
            .child(
                Input::new(&self.blocks.active_input)
                    .appearance(false)
                    .text_size(font_size)
                    .line_height(line_height)
                    .p_0(),
            )
            .children(positions.into_iter().map(|(bounds, row)| {
                div()
                    .absolute()
                    .left(bounds.origin.x + px(8.))
                    .right_0()
                    .top(bounds.origin.y)
                    .h(bounds.size.height)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(self.render_calculation_pill(row, cx))
            }))
            .into_any_element()
    }

    fn render_table_block(
        &self,
        block_index: usize,
        block_id: BlockId,
        headers: &[String],
        rows: &[Vec<String>],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_target = self.blocks.table_target;
        let col_count = headers.len().max(1);

        let header_row = div()
            .w_full()
            .flex()
            .bg(theme::surface_subtle())
            .border_b_1()
            .border_color(theme::border_subtle())
            .children(headers.iter().enumerate().map(|(c, text)| {
                let is_editing = active_target
                    == Some(TableCellTarget {
                        block_id,
                        row: None,
                        col: c,
                    });
                let val = text.clone();
                div()
                    .id(("tbl-h", block_index * 1000 + c))
                    .flex_1()
                    .min_w(px(80.))
                    .px_2p5()
                    .py_1p5()
                    .border_r_1()
                    .border_color(theme::border_subtle())
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::ink_secondary())
                    .cursor_text()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let target = TableCellTarget {
                            block_id,
                            row: None,
                            col: c,
                        };
                        if this.blocks.table_target == Some(target) {
                            return;
                        }
                        this.commit_table_cell(window, cx);
                        this.blocks.selected_blocks.clear();
                        this.blocks.selection_anchor = None;
                        this.blocks.block_menu = None;
                        this.blocks.typing = None;
                        this.clear_block_completion();
                        this.blocks.table_target = Some(target);
                        this.blocks.table_input.update(cx, |input, cx| {
                            input.set_value(val.clone(), window, cx);
                            input.focus(window, cx);
                        });
                        cx.notify();
                    }))
                    .child(if is_editing {
                        Input::new(&self.blocks.table_input)
                            .appearance(false)
                            .p_0()
                            .into_any_element()
                    } else {
                        div().child(text.clone()).into_any_element()
                    })
            }));

        let body_rows = rows.iter().enumerate().map(|(r, row)| {
            div()
                .w_full()
                .flex()
                .border_b_1()
                .border_color(theme::border_subtle())
                .children((0..col_count).map(|c| {
                    let cell_text = row.get(c).cloned().unwrap_or_default();
                    let is_editing = active_target
                        == Some(TableCellTarget {
                            block_id,
                            row: Some(r),
                            col: c,
                        });
                    let val = cell_text.clone();
                    div()
                        .id(("tbl-c", block_index * 10000 + r * 100 + c))
                        .flex_1()
                        .min_w(px(80.))
                        .px_2p5()
                        .py_1p5()
                        .border_r_1()
                        .border_color(theme::border_subtle())
                        .text_sm()
                        .text_color(theme::ink())
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let target = TableCellTarget {
                                block_id,
                                row: Some(r),
                                col: c,
                            };
                            if this.blocks.table_target == Some(target) {
                                return;
                            }
                            this.commit_table_cell(window, cx);
                            this.blocks.selected_blocks.clear();
                            this.blocks.selection_anchor = None;
                            this.blocks.block_menu = None;
                            this.blocks.typing = None;
                            this.clear_block_completion();
                            this.blocks.table_target = Some(target);
                            this.blocks.table_input.update(cx, |input, cx| {
                                input.set_value(val.clone(), window, cx);
                                input.focus(window, cx);
                            });
                            cx.notify();
                        }))
                        .child(if is_editing {
                            Input::new(&self.blocks.table_input)
                                .appearance(false)
                                .p_0()
                                .into_any_element()
                        } else if cell_text.is_empty() {
                            div()
                                .text_color(theme::ink_subtle())
                                .child("—")
                                .into_any_element()
                        } else {
                            div().child(cell_text).into_any_element()
                        })
                }))
        });

        div()
            .w_full()
            .my_1()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(theme::border_card())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header_row)
            .children(body_rows)
            .child(
                div()
                    .px_2()
                    .py_1()
                    .bg(theme::surface_subtle())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new(("tbl-add-row", block_index))
                            .label("+ Row")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.push_block_undo();
                                if let Some(block) = this.blocks.doc.get_mut(block_id)
                                    && let BlockKind::Table { headers, rows } = &mut block.kind
                                {
                                    rows.push(vec![String::new(); headers.len().max(1)]);
                                }
                                this.commit_block_document(window, cx);
                            })),
                    )
                    .child(
                        Button::new(("tbl-add-col", block_index))
                            .label("+ Column")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.push_block_undo();
                                if let Some(block) = this.blocks.doc.get_mut(block_id)
                                    && let BlockKind::Table { headers, rows } = &mut block.kind
                                {
                                    headers.push(format!("Col {}", headers.len() + 1));
                                    for row in rows.iter_mut() {
                                        row.push(String::new());
                                    }
                                }
                                this.commit_block_document(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_view_block(
        &mut self,
        index: usize,
        _block_id: BlockId,
        view_id: ViewSpecId,
        ephemeral: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // If this view block matches the currently active Live View, render the full
        // interactive Live View card right inside the block flow!
        if self.state.view.as_ref().is_some_and(|v| v.id == view_id)
            && let Some(card) = self.render_embedded_view(window, cx)
        {
            return div()
                .w_full()
                .my_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .when(ephemeral, |wrap| {
                    wrap.child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(theme::ink_muted())
                            .child("Ephemeral view block — pin to keep in this note"),
                    )
                })
                .child(card)
                .into_any_element();
        }

        // If it's another pinned view stored in this note, show a compact clickable block to activate it.
        if let Some(pinned) = self.state.pinned.iter().find(|v| v.id == view_id).cloned() {
            let label = pinned.label.clone();
            return div()
                .id(("blk-view-stub", index))
                .w_full()
                .my_1()
                .px_3()
                .py_2()
                .rounded(px(theme::RADIUS_MD))
                .bg(theme::surface_subtle())
                .border_1()
                .border_color(theme::border_card())
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .hover(|s| s.border_color(theme::claude_warm()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.view = Some(pinned.clone());
                    this.activate_view_ui();
                    this.set_lens_mode(inline::LensMode::Embedded);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icons::icon_sized(
                            icons::SPARKLES,
                            14.0,
                            theme::claude_warm(),
                        ))
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(theme::ink())
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::ink_muted())
                        .child("Click to expand Live View"),
                )
                .into_any_element();
        }

        div().into_any_element()
    }

    fn render_block_action_menu(&self, block_id: BlockId, cx: &mut Context<Self>) -> AnyElement {
        let mut bar = div()
            .ml(px(48.))
            .mt_1()
            .mb_1()
            .px_2()
            .py_1()
            .rounded(px(theme::RADIUS_MD))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::border_card())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for (id, label, conv) in [
            ("bm-p", "Text", BlockConversion::Paragraph),
            ("bm-h1", "H1", BlockConversion::Heading(1)),
            ("bm-h2", "H2", BlockConversion::Heading(2)),
            ("bm-ul", "Bullet", BlockConversion::BulletedList),
            ("bm-ol", "Numbered", BlockConversion::NumberedList),
            ("bm-todo", "To-do", BlockConversion::Checklist),
            ("bm-quote", "Quote", BlockConversion::Quote),
            ("bm-code", "Code", BlockConversion::Code),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        if this.blocks.doc.convert_blocks(&[block_id], conv) {
                            this.blocks.block_menu = None;
                            this.commit_block_document(window, cx);
                        }
                    })),
            );
        }

        bar = bar.child(div().w(px(1.)).h(px(14.)).bg(theme::border_subtle()).mx_1());

        for color in TextColor::ALL {
            let swatch = theme::block_text_color(color);
            bar = bar.child(
                div()
                    .id(("bm-color", color as usize))
                    .size(px(18.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(theme::sidebar_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        let target = (color != TextColor::Default).then_some(color);
                        if this.blocks.doc.set_blocks_color(&[block_id], target) {
                            this.blocks.block_menu = None;
                            this.commit_block_document(window, cx);
                        }
                    }))
                    .child(div().size(px(10.)).rounded_full().bg(swatch)),
            );
        }

        bar = bar
            .child(div().w(px(1.)).h(px(14.)).bg(theme::border_subtle()).mx_1())
            .child(
                Button::new("bm-dup")
                    .label("Duplicate")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        this.blocks.doc.duplicate_blocks(&[block_id]);
                        this.blocks.block_menu = None;
                        this.commit_block_document(window, cx);
                    })),
            )
            .child(
                Button::new("bm-del")
                    .label("Delete")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        this.blocks.doc.remove_blocks(&[block_id]);
                        this.blocks.block_menu = None;
                        this.blocks.selected_blocks.clear();
                        this.sync_focused_block_input(window, cx);
                        this.commit_block_document(window, cx);
                    })),
            );

        bar.into_any_element()
    }

    fn render_slash_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.blocks.slash_menu.as_ref()?;
        let commands = menu.filtered();
        if commands.is_empty() {
            return None;
        }
        let selected = menu.selected.min(commands.len() - 1);

        Some(
            div()
                .id("slash-menu")
                .absolute()
                .left(px(EDITOR_PAD_X + 52.0))
                .top(px(56.0))
                .w(px(264.0))
                .max_h(px(320.0))
                .overflow_y_scroll()
                .rounded(px(theme::RADIUS_LG))
                .bg(theme::surface_elevated())
                .border_1()
                .border_color(theme::border_card())
                .shadow_md()
                .p_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .font_medium()
                        .text_color(theme::ink_muted())
                        .child("Insert or turn into"),
                )
                .children(commands.into_iter().enumerate().map(|(idx, cmd)| {
                    let is_active = idx == selected;
                    div()
                        .id(("slash-item", idx))
                        .px_2()
                        .py_1p5()
                        .rounded(px(theme::RADIUS_SM))
                        .cursor_pointer()
                        .when(is_active, |d| d.bg(theme::sidebar_active()))
                        .hover(|s| s.bg(theme::sidebar_hover()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.execute_slash_command(cmd.action, window, cx);
                        }))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(theme::ink())
                                .child(cmd.label),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::ink_muted())
                                .child(cmd.hint),
                        )
                }))
                .into_any_element(),
        )
    }

    fn render_block_mention_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let links = self.links.as_ref()?;
        if links.is_empty() {
            return None;
        }
        let selected = self.mention_selected.min(links.len() - 1);
        Some(
            div()
                .id("block-mention-menu")
                .absolute()
                .left(px(EDITOR_PAD_X + 52.0))
                .top(px(56.0))
                .w(px(264.0))
                .rounded(px(theme::RADIUS_LG))
                .bg(theme::surface_elevated())
                .border_1()
                .border_color(theme::border_card())
                .shadow_md()
                .p_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(links.iter().cloned().enumerate().map(|(idx, candidate)| {
                    let is_active = idx == selected;
                    let title = candidate.title.clone();
                    div()
                        .id(("blk-mention", idx))
                        .px_2()
                        .py_1p5()
                        .rounded(px(theme::RADIUS_SM))
                        .cursor_pointer()
                        .when(is_active, |d| d.bg(theme::sidebar_active()))
                        .hover(|s| s.bg(theme::sidebar_hover()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.insert_block_mention(candidate.clone(), window, cx);
                        }))
                        .child(div().text_sm().text_color(theme::ink()).child(title))
                }))
                .into_any_element(),
        )
    }
}

struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1()
            .rounded(px(theme::RADIUS_MD))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::claude_warm())
            .shadow_md()
            .text_xs()
            .font_medium()
            .text_color(theme::ink())
            .child(self.label.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_paste_creates_a_heading_quote_and_continuable_checklist() {
        let mut doc = BlockDocument::empty();
        let id = doc.blocks[0].id;
        let before = doc.clone();
        let mut history = DocumentHistory::default();
        let (focus, cursor) = paste_markdown_blocks(
            &mut doc,
            id,
            0..0,
            "# Checklist de lectura\n\n> Nota rápida para probar bloques y formato.\n\n- [ ] Leer arquitectura del proyecto\n- [ ] Probar selección de texto y pasarla a negrita\n- [ ] Presionar Enter al final para continuar la lista",
            &mut history,
        )
        .expect("Markdown paste should be handled by the block editor");

        assert_eq!(doc.blocks.len(), 7);
        assert_eq!(doc.blocks[0].id, id);
        assert!(matches!(
            doc.blocks[0].kind,
            BlockKind::Heading { level: 1, .. }
        ));
        assert_eq!(doc.blocks[0].plain_text(), "Checklist de lectura");
        assert!(matches!(doc.blocks[2].kind, BlockKind::Quote { .. }));
        assert_eq!(
            doc.blocks[2].plain_text(),
            "Nota rápida para probar bloques y formato."
        );
        for (block, text) in doc.blocks[4..].iter().zip([
            "Leer arquitectura del proyecto",
            "Probar selección de texto y pasarla a negrita",
            "Presionar Enter al final para continuar la lista",
        ]) {
            assert!(matches!(
                block.kind,
                BlockKind::Checklist { checked: false, .. }
            ));
            assert_eq!(block.plain_text(), text);
        }
        assert_eq!(focus, doc.blocks[6].id);
        assert_eq!(cursor, doc.blocks[6].plain_text().len());
        let pasted = doc.clone();
        let next = doc.split_block(focus, cursor).unwrap();
        assert!(matches!(
            doc.get(next).unwrap().kind,
            BlockKind::Checklist { checked: false, .. }
        ));
        assert_eq!(history.undo(pasted), Some(before));
    }

    #[test]
    fn markdown_paste_preserves_surrounding_marks_and_leaves_literal_fields_alone() {
        let mut doc = BlockDocument::from_markdown("**á**🍃*é*\n```js\n// example\n```");
        let id = doc.blocks[0].id;
        let code = doc.blocks[1].clone();
        let before = doc.clone();
        let mut history = DocumentHistory::default();
        assert_eq!(paste_markdown_blocks(&mut doc, id, 2..6, "plain text", &mut history), None);
        assert_eq!(paste_markdown_blocks(&mut doc, code.id, 0..0, "# Literal", &mut history), None);
        assert_eq!(doc, before);
        assert!(!history.can_undo());

        paste_markdown_blocks(&mut doc, id, 2..6, "- [x] Done", &mut history).unwrap();
        assert_eq!(doc.blocks[0].id, id);
        assert_eq!(doc.blocks[3], code);
        assert!(matches!(doc.blocks[1].kind, BlockKind::Checklist { checked: true, .. }));
        assert_eq!(doc.blocks[0].plain_text(), "á");
        assert_eq!(doc.blocks[2].plain_text(), "é");
        assert!(doc.blocks[0].runs().unwrap()[0].marks.bold);
        assert!(doc.blocks[2].runs().unwrap()[0].marks.italic);
        assert_eq!(history.undo(doc), Some(before));
    }

    #[test]
    fn normalized_markdown_cannot_route_run_to_another_fence() {
        let raw = "# Prefix              \n```js\n1+1\n```\n```js\n2+2\n```";
        let doc = BlockDocument::from_markdown(raw);
        let projection = doc.to_markdown_with_map();
        let visible_second = projection.span_for_block(doc.blocks[2].id).unwrap();
        let stored = notes_runner::extract_code_blocks(raw);
        assert_eq!(stored[0].source_bytes.start, visible_second.bytes.start);
        let rendered = notes_runner::extract_code_blocks(&projection.markdown);
        assert!(executable_for_block(&rendered, &stored, visible_second).is_none());
    }

    #[test]
    fn an_unlabeled_fence_does_not_claim_the_next_fences_run_action() {
        let doc = BlockDocument::from_markdown("```\nexample\n```\n```js\n2 + 2\n```");
        let projection = doc.to_markdown_with_map();
        let executable = notes_runner::extract_code_blocks(&projection.markdown);
        let first = projection.span_for_block(doc.blocks[0].id).unwrap();
        let second = projection.span_for_block(doc.blocks[1].id).unwrap();

        assert!(executable_for_block(&executable, &executable, first).is_none());
        let (_, block) = executable_for_block(&executable, &executable, second).unwrap();
        assert_eq!(block.code.trim(), "2 + 2");
    }

    #[test]
    fn multiline_annotations_keep_distinct_lines_and_blank_rows() {
        let text = "Personas: 4\n\nHotel por noche: $120\nTransporte: $300";
        let offsets = [2, 3].map(|line| line_end_offset(text, line));
        assert_eq!(offsets[0], text.find("\nTransporte"));
        assert_eq!(offsets[1], Some(text.len()));
        assert_ne!(offsets[0], offsets[1]);
        assert_eq!(line_end_offset(text, 4), None);
    }

    #[test]
    fn undo_removes_a_typing_burst_before_the_structural_edit() {
        let mut doc = BlockDocument::from_markdown("Alpha");
        let mut history = DocumentHistory::default();
        let mut typing = None;
        history.push_before_edit(doc.clone());
        let id = doc.insert_block_after(Some(doc.blocks[0].id), Block::paragraph(""));
        let now = Instant::now();
        for text in ["a", "ab"] {
            record_block_typing(&doc, &mut history, &mut typing, id, now);
            doc.get_mut(id).unwrap().set_plain_text(text);
        }
        let undone = history.undo(doc.clone()).unwrap();
        assert_eq!(undone.get(id).unwrap().plain_text(), "");
        assert_eq!(history.redo(undone).unwrap(), doc);
    }

    #[test]
    fn code_shortcut_keeps_inline_spans_and_preserves_opening_fence_language() {
        assert_eq!(detect_markdown_shortcut("```literal``` "), None);
        assert_eq!(
            detect_markdown_shortcut("```js "),
            Some((BlockConversion::Code, "js".into())),
        );
    }

    #[test]
    fn markdown_shortcuts_detect_headings_lists_checklists_quotes_and_code() {
        assert_eq!(
            detect_markdown_shortcut("# Title"),
            Some((BlockConversion::Heading(1), "Title".into()))
        );
        assert_eq!(
            detect_markdown_shortcut("## Section"),
            Some((BlockConversion::Heading(2), "Section".into()))
        );
        assert_eq!(
            detect_markdown_shortcut("- Item"),
            Some((BlockConversion::BulletedList, "Item".into()))
        );
        assert_eq!(
            detect_markdown_shortcut("1. First"),
            Some((BlockConversion::NumberedList, "First".into()))
        );
        assert_eq!(
            detect_markdown_shortcut("[] Buy flour"),
            Some((BlockConversion::Checklist, "Buy flour".into()))
        );
        assert_eq!(
            detect_markdown_shortcut("> Note"),
            Some((BlockConversion::Quote, "Note".into()))
        );
        assert_eq!(
            detect_markdown_shortcut("``` "),
            Some((BlockConversion::Code, String::new()))
        );
    }

    #[test]
    fn slash_menu_filters_by_id_label_and_hint() {
        let menu = SlashMenuState {
            block_id: BlockId::new(),
            query: "todo".into(),
            selected: 0,
        };
        let results = menu.filtered();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "todo");

        let view_menu = SlashMenuState {
            block_id: BlockId::new(),
            query: "live".into(),
            selected: 0,
        };
        assert!(view_menu.filtered().iter().any(|c| c.id == "view"));
    }
}
