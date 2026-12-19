use std::ops::Range;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ViewSpecId;

pub const BLOCK_DOCUMENT_VERSION: u32 = 1;
pub const MAX_BLOCK_INDENT: u8 = 6;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlockId(pub Uuid);

impl BlockId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }
}

impl Default for BlockId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum TextColor {
    #[default]
    Default,
    Gray,
    Red,
    Orange,
    Amber,
    Green,
    Blue,
    Purple,
}

impl TextColor {
    pub const ALL: [Self; 8] = [
        Self::Default,
        Self::Gray,
        Self::Red,
        Self::Orange,
        Self::Amber,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Gray => "Gray",
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Amber => "Amber",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TextMarks {
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub strikethrough: bool,
    #[serde(default)]
    pub code: bool,
    #[serde(default)]
    pub color: Option<TextColor>,
    #[serde(default)]
    pub background: Option<TextColor>,
    #[serde(default)]
    pub link: Option<String>,
}

impl TextMarks {
    pub fn is_plain(&self) -> bool {
        !self.bold
            && !self.italic
            && !self.underline
            && !self.strikethrough
            && !self.code
            && self.color.is_none()
            && self.background.is_none()
            && self.link.is_none()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MarkAction {
    ToggleBold,
    ToggleItalic,
    ToggleUnderline,
    ToggleStrikethrough,
    ToggleCode,
    SetColor(Option<TextColor>),
    SetBackground(Option<TextColor>),
    SetLink(Option<String>),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    pub text: String,
    #[serde(default)]
    pub marks: TextMarks,
}

impl TextRun {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            marks: TextMarks::default(),
        }
    }

    pub fn styled(text: impl Into<String>, marks: TextMarks) -> Self {
        Self {
            text: text.into(),
            marks,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockConversion {
    Paragraph,
    Heading(u8),
    BulletedList,
    NumberedList,
    Checklist,
    Quote,
    Code,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BlockKind {
    Paragraph {
        runs: Vec<TextRun>,
    },
    Heading {
        level: u8,
        runs: Vec<TextRun>,
    },
    BulletedList {
        runs: Vec<TextRun>,
        #[serde(default)]
        indent: u8,
    },
    NumberedList {
        runs: Vec<TextRun>,
        #[serde(default)]
        indent: u8,
    },
    Checklist {
        checked: bool,
        runs: Vec<TextRun>,
        #[serde(default)]
        indent: u8,
    },
    Quote {
        runs: Vec<TextRun>,
    },
    Code {
        language: String,
        code: String,
    },
    Divider,
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    View {
        view_id: ViewSpecId,
        #[serde(default)]
        ephemeral: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub id: BlockId,
    pub kind: BlockKind,
    #[serde(default)]
    pub color: Option<TextColor>,
}

impl Block {
    pub fn paragraph(text: impl Into<String>) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Paragraph {
                runs: normalize_runs(vec![TextRun::plain(text)]),
            },
            color: None,
        }
    }

    pub fn heading(level: u8, text: impl Into<String>) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Heading {
                level: level.clamp(1, 6),
                runs: normalize_runs(vec![TextRun::plain(text)]),
            },
            color: None,
        }
    }

    pub fn bulleted(text: impl Into<String>, indent: u8) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::BulletedList {
                runs: normalize_runs(vec![TextRun::plain(text)]),
                indent: indent.min(MAX_BLOCK_INDENT),
            },
            color: None,
        }
    }

    pub fn numbered(text: impl Into<String>, indent: u8) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::NumberedList {
                runs: normalize_runs(vec![TextRun::plain(text)]),
                indent: indent.min(MAX_BLOCK_INDENT),
            },
            color: None,
        }
    }

    pub fn checklist(checked: bool, text: impl Into<String>, indent: u8) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Checklist {
                checked,
                runs: normalize_runs(vec![TextRun::plain(text)]),
                indent: indent.min(MAX_BLOCK_INDENT),
            },
            color: None,
        }
    }

    pub fn quote(text: impl Into<String>) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Quote {
                runs: normalize_runs(vec![TextRun::plain(text)]),
            },
            color: None,
        }
    }

    pub fn code(language: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Code {
                language: language.into(),
                code: code.into(),
            },
            color: None,
        }
    }

    pub fn divider() -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Divider,
            color: None,
        }
    }

    pub fn table(headers: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Table { headers, rows },
            color: None,
        }
    }

    pub fn view(view_id: ViewSpecId, ephemeral: bool) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::View { view_id, ephemeral },
            color: None,
        }
    }

    pub fn duplicate(&self) -> Self {
        Self {
            id: BlockId::new(),
            kind: self.kind.clone(),
            color: self.color,
        }
    }

    pub fn is_text_block(&self) -> bool {
        self.runs().is_some()
    }

    pub fn is_ephemeral_view(&self) -> bool {
        matches!(
            self.kind,
            BlockKind::View {
                ephemeral: true,
                ..
            }
        )
    }

    pub fn runs(&self) -> Option<&[TextRun]> {
        match &self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs } => Some(runs),
            BlockKind::Code { .. }
            | BlockKind::Divider
            | BlockKind::Table { .. }
            | BlockKind::View { .. } => None,
        }
    }

    pub fn runs_mut(&mut self) -> Option<&mut Vec<TextRun>> {
        match &mut self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs } => Some(runs),
            BlockKind::Code { .. }
            | BlockKind::Divider
            | BlockKind::Table { .. }
            | BlockKind::View { .. } => None,
        }
    }

    pub fn plain_text(&self) -> String {
        match &self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs } => runs_plain_text(runs),
            BlockKind::Code { code, .. } => code.clone(),
            BlockKind::Divider | BlockKind::View { .. } => String::new(),
            BlockKind::Table { headers, rows } => {
                let mut out = Vec::with_capacity(rows.len() + 1);
                out.push(headers.join(" | "));
                for row in rows {
                    out.push(row.join(" | "));
                }
                out.join("\n")
            }
        }
    }

    pub fn set_plain_text(&mut self, text: &str) -> bool {
        match &mut self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs } => {
                let updated = update_plain_text_preserving_marks(runs, text);
                if updated == *runs {
                    return false;
                }
                *runs = updated;
                true
            }
            BlockKind::Code { code, .. } => {
                if code == text {
                    return false;
                }
                *code = text.to_owned();
                true
            }
            BlockKind::Divider | BlockKind::Table { .. } | BlockKind::View { .. } => false,
        }
    }

    pub fn indent(&self) -> u8 {
        match &self.kind {
            BlockKind::BulletedList { indent, .. }
            | BlockKind::NumberedList { indent, .. }
            | BlockKind::Checklist { indent, .. } => *indent,
            _ => 0,
        }
    }

    /// Converts a compatible block to a new kind while preserving its stable `BlockId`.
    pub fn convert_to(&mut self, target: BlockConversion) -> bool {
        let existing_indent = self.indent();
        let (runs, plain) = match &self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs } => (runs.clone(), runs_plain_text(runs)),
            BlockKind::Code { code, .. } => (
                normalize_runs(vec![TextRun::plain(code.clone())]),
                code.clone(),
            ),
            BlockKind::Divider | BlockKind::Table { .. } | BlockKind::View { .. } => {
                return false;
            }
        };
        let next = match target {
            BlockConversion::Paragraph => BlockKind::Paragraph { runs },
            BlockConversion::Heading(level) => BlockKind::Heading {
                level: level.clamp(1, 6),
                runs,
            },
            BlockConversion::BulletedList => BlockKind::BulletedList {
                runs,
                indent: existing_indent,
            },
            BlockConversion::NumberedList => BlockKind::NumberedList {
                runs,
                indent: existing_indent,
            },
            BlockConversion::Checklist => BlockKind::Checklist {
                checked: matches!(self.kind, BlockKind::Checklist { checked: true, .. }),
                runs,
                indent: existing_indent,
            },
            BlockConversion::Quote => BlockKind::Quote { runs },
            BlockConversion::Code => BlockKind::Code {
                language: match &self.kind {
                    BlockKind::Code { language, .. } => language.clone(),
                    _ => String::new(),
                },
                code: plain,
            },
        };
        if next == self.kind {
            return false;
        }
        self.kind = next;
        true
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockLineSpan {
    pub block_id: BlockId,
    pub block_index: usize,
    /// Zero-based line range in the projected markdown (end exclusive).
    pub lines: Range<usize>,
    /// UTF-8 byte range in the projected markdown (end exclusive).
    pub bytes: Range<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkdownProjection {
    pub markdown: String,
    pub spans: Vec<BlockLineSpan>,
}

impl MarkdownProjection {
    pub fn block_for_line(&self, line: usize) -> Option<BlockId> {
        self.spans
            .iter()
            .find(|span| span.lines.contains(&line))
            .map(|span| span.block_id)
    }

    pub fn span_for_block(&self, block_id: BlockId) -> Option<&BlockLineSpan> {
        self.spans.iter().find(|span| span.block_id == block_id)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockDocument {
    #[serde(default = "default_version")]
    pub version: u32,
    pub blocks: Vec<Block>,
}

const fn default_version() -> u32 {
    BLOCK_DOCUMENT_VERSION
}

impl Default for BlockDocument {
    fn default() -> Self {
        Self::empty()
    }
}

impl BlockDocument {
    pub fn empty() -> Self {
        Self {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![Block::paragraph("")],
        }
    }

    pub fn ensure_non_empty(&mut self) {
        if self.blocks.is_empty() {
            self.blocks.push(Block::paragraph(""));
        }
    }

    pub fn without_ephemeral_views(&self) -> Self {
        let mut blocks: Vec<Block> = self
            .blocks
            .iter()
            .filter(|block| !block.is_ephemeral_view())
            .cloned()
            .collect();
        if blocks.is_empty() {
            blocks.push(Block::paragraph(""));
        }
        Self {
            version: self.version,
            blocks,
        }
    }

    pub fn index_of(&self, id: BlockId) -> Option<usize> {
        self.blocks.iter().position(|block| block.id == id)
    }

    pub fn get(&self, id: BlockId) -> Option<&Block> {
        self.blocks.iter().find(|block| block.id == id)
    }

    pub fn get_mut(&mut self, id: BlockId) -> Option<&mut Block> {
        self.blocks.iter_mut().find(|block| block.id == id)
    }

    pub fn insert_block_at(&mut self, index: usize, block: Block) -> BlockId {
        let id = block.id;
        let idx = index.min(self.blocks.len());
        self.blocks.insert(idx, block);
        id
    }

    pub fn insert_block_after(&mut self, after: Option<BlockId>, block: Block) -> BlockId {
        let index = after
            .and_then(|id| self.index_of(id))
            .map_or(self.blocks.len(), |idx| idx + 1);
        self.insert_block_at(index, block)
    }

    pub fn remove_blocks(&mut self, ids: &[BlockId]) -> Vec<Block> {
        let mut removed = Vec::new();
        self.blocks.retain(|block| {
            if ids.contains(&block.id) {
                removed.push(block.clone());
                false
            } else {
                true
            }
        });
        self.ensure_non_empty();
        removed
    }

    /// Moves all blocks in `ids` (preserving their document order) to `target_index`
    /// in the original document coordinates.
    pub fn move_blocks(&mut self, ids: &[BlockId], target_index: usize) -> bool {
        if ids.is_empty() {
            return false;
        }
        let target_index = target_index.min(self.blocks.len());
        let mut moving = Vec::new();
        let mut remaining = Vec::with_capacity(self.blocks.len());
        let mut adjusted_target = target_index;

        for (idx, block) in self.blocks.iter().enumerate() {
            if ids.contains(&block.id) {
                moving.push(block.clone());
                if idx < target_index {
                    adjusted_target = adjusted_target.saturating_sub(1);
                }
            } else {
                remaining.push(block.clone());
            }
        }
        if moving.is_empty() {
            return false;
        }
        let insert_at = adjusted_target.min(remaining.len());
        let mut next = Vec::with_capacity(self.blocks.len());
        next.extend(remaining[..insert_at].iter().cloned());
        next.extend(moving);
        next.extend(remaining[insert_at..].iter().cloned());
        if next == self.blocks {
            return false;
        }
        self.blocks = next;
        true
    }

    pub fn move_blocks_by(&mut self, ids: &[BlockId], delta: isize) -> bool {
        if ids.is_empty() || delta == 0 {
            return false;
        }
        let indices: Vec<usize> = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(idx, block)| ids.contains(&block.id).then_some(idx))
            .collect();
        if indices.is_empty() {
            return false;
        }
        if delta < 0 {
            let first = indices[0];
            if first == 0 {
                return false;
            }
            let target = first.saturating_sub(delta.unsigned_abs());
            self.move_blocks(ids, target)
        } else {
            let last = *indices.last().unwrap();
            if last + 1 >= self.blocks.len() {
                return false;
            }
            let target = (last + 1 + delta as usize).min(self.blocks.len());
            self.move_blocks(ids, target)
        }
    }

    pub fn convert_blocks(&mut self, ids: &[BlockId], target: BlockConversion) -> bool {
        let mut changed = false;
        for block in &mut self.blocks {
            if ids.contains(&block.id) && block.convert_to(target) {
                changed = true;
            }
        }
        changed
    }

    pub fn set_blocks_color(&mut self, ids: &[BlockId], color: Option<TextColor>) -> bool {
        let normalized = color.filter(|c| *c != TextColor::Default);
        let mut changed = false;
        for block in &mut self.blocks {
            if ids.contains(&block.id) && block.color != normalized {
                block.color = normalized;
                changed = true;
            }
        }
        changed
    }

    pub fn indent_blocks(&mut self, ids: &[BlockId], delta: i8) -> bool {
        if delta == 0 {
            return false;
        }
        let mut changed = false;
        for block in &mut self.blocks {
            if !ids.contains(&block.id) {
                continue;
            }
            match &mut block.kind {
                BlockKind::BulletedList { indent, .. }
                | BlockKind::NumberedList { indent, .. }
                | BlockKind::Checklist { indent, .. } => {
                    let next = if delta > 0 {
                        indent.saturating_add(delta as u8).min(MAX_BLOCK_INDENT)
                    } else {
                        indent.saturating_sub(delta.unsigned_abs())
                    };
                    if next != *indent {
                        *indent = next;
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        changed
    }

    pub fn duplicate_blocks(&mut self, ids: &[BlockId]) -> Vec<BlockId> {
        let mut last_idx = None;
        let mut copies = Vec::new();
        for (idx, block) in self.blocks.iter().enumerate() {
            if ids.contains(&block.id) {
                last_idx = Some(idx);
                copies.push(block.duplicate());
            }
        }
        let Some(insert_after) = last_idx else {
            return Vec::new();
        };
        let new_ids: Vec<BlockId> = copies.iter().map(|b| b.id).collect();
        let insert_at = insert_after + 1;
        for (offset, copy) in copies.into_iter().enumerate() {
            self.blocks.insert(insert_at + offset, copy);
        }
        new_ids
    }

    pub fn split_block(&mut self, id: BlockId, byte_offset: usize) -> Option<BlockId> {
        let idx = self.index_of(id)?;
        let block = &self.blocks[idx];
        let runs = block.runs()?;
        let plain = runs_plain_text(runs);

        // Pressing Enter on an empty list/checklist/quote item exits back to a Paragraph.
        if plain.is_empty()
            && matches!(
                block.kind,
                BlockKind::BulletedList { .. }
                    | BlockKind::NumberedList { .. }
                    | BlockKind::Checklist { .. }
                    | BlockKind::Quote { .. }
            )
        {
            self.blocks[idx].kind = BlockKind::Paragraph { runs: Vec::new() };
            return Some(id);
        }

        let offset = clamp_char_boundary(&plain, byte_offset);
        let (left_runs, right_runs) = split_runs_at(runs, offset);

        let next_kind = match &self.blocks[idx].kind {
            BlockKind::Paragraph { .. } | BlockKind::Heading { .. } => {
                BlockKind::Paragraph { runs: right_runs }
            }
            BlockKind::BulletedList { indent, .. } => BlockKind::BulletedList {
                runs: right_runs,
                indent: *indent,
            },
            BlockKind::NumberedList { indent, .. } => BlockKind::NumberedList {
                runs: right_runs,
                indent: *indent,
            },
            BlockKind::Checklist { indent, .. } => BlockKind::Checklist {
                checked: false,
                runs: right_runs,
                indent: *indent,
            },
            BlockKind::Quote { .. } => BlockKind::Quote { runs: right_runs },
            _ => return None,
        };

        if let Some(target_runs) = self.blocks[idx].runs_mut() {
            *target_runs = left_runs;
        }
        let new_block = Block {
            id: BlockId::new(),
            kind: next_kind,
            color: self.blocks[idx].color,
        };
        let new_id = new_block.id;
        self.blocks.insert(idx + 1, new_block);
        Some(new_id)
    }

    pub fn merge_with_previous(&mut self, id: BlockId) -> Option<(BlockId, usize)> {
        let idx = self.index_of(id)?;
        // Backspace at offset 0 on a non-paragraph text block first turns it into a Paragraph.
        if matches!(
            self.blocks[idx].kind,
            BlockKind::Heading { .. }
                | BlockKind::BulletedList { .. }
                | BlockKind::NumberedList { .. }
                | BlockKind::Checklist { .. }
                | BlockKind::Quote { .. }
        ) {
            self.blocks[idx].convert_to(BlockConversion::Paragraph);
            return Some((id, 0));
        }

        if idx == 0 {
            return None;
        }
        let prev_is_text = self.blocks[idx - 1].is_text_block();
        let curr_runs = self.blocks[idx].runs()?.to_vec();
        if !prev_is_text {
            // If previous block is a Divider, remove the divider.
            if matches!(self.blocks[idx - 1].kind, BlockKind::Divider) {
                self.blocks.remove(idx - 1);
                return Some((id, 0));
            }
            return None;
        }
        let prev_id = self.blocks[idx - 1].id;
        let join_offset = self.blocks[idx - 1].plain_text().len();
        if let Some(prev_runs) = self.blocks[idx - 1].runs_mut() {
            let mut merged = std::mem::take(prev_runs);
            merged.extend(curr_runs);
            *prev_runs = normalize_runs(merged);
        }
        self.blocks.remove(idx);
        Some((prev_id, join_offset))
    }

    pub fn apply_mark(
        &mut self,
        id: BlockId,
        byte_range: Range<usize>,
        action: MarkAction,
    ) -> bool {
        let Some(block) = self.get_mut(id) else {
            return false;
        };
        let Some(runs) = block.runs_mut() else {
            return false;
        };
        let updated = apply_mark_to_range(runs, byte_range, action);
        if updated == *runs {
            return false;
        }
        *runs = updated;
        true
    }

    pub fn toggle_checklist(&mut self, id: BlockId, checked: Option<bool>) -> bool {
        let Some(block) = self.get_mut(id) else {
            return false;
        };
        let BlockKind::Checklist { checked: state, .. } = &mut block.kind else {
            return false;
        };
        let next = checked.unwrap_or(!*state);
        if *state == next {
            return false;
        }
        *state = next;
        true
    }

    pub fn upsert_view_block(
        &mut self,
        view_id: ViewSpecId,
        ephemeral: bool,
        after_block: Option<BlockId>,
    ) -> BlockId {
        if let Some(existing) = self.blocks.iter_mut().find(|block| {
            matches!(block.kind, BlockKind::View { view_id: id, .. } if id == view_id)
        }) {
            if let BlockKind::View {
                ephemeral: flag, ..
            } = &mut existing.kind
            {
                *flag = ephemeral;
            }
            return existing.id;
        }
        self.insert_block_after(after_block, Block::view(view_id, ephemeral))
    }

    pub fn set_view_pinned(&mut self, view_id: ViewSpecId, pinned: bool) -> bool {
        let Some(block) = self.blocks.iter_mut().find(|block| {
            matches!(block.kind, BlockKind::View { view_id: id, .. } if id == view_id)
        }) else {
            return false;
        };
        if let BlockKind::View { ephemeral, .. } = &mut block.kind {
            let next_ephemeral = !pinned;
            if *ephemeral != next_ephemeral {
                *ephemeral = next_ephemeral;
                return true;
            }
        }
        false
    }

    pub fn remove_view_block(&mut self, view_id: ViewSpecId) -> bool {
        let before = self.blocks.len();
        self.blocks.retain(|block| {
            !matches!(block.kind, BlockKind::View { view_id: id, .. } if id == view_id)
        });
        let changed = self.blocks.len() != before;
        self.ensure_non_empty();
        changed
    }

    pub fn view_block_id(&self, view_id: ViewSpecId) -> Option<BlockId> {
        self.blocks.iter().find_map(|block| match block.kind {
            BlockKind::View { view_id: id, .. } if id == view_id => Some(block.id),
            _ => None,
        })
    }

    pub fn to_markdown(&self) -> String {
        self.to_markdown_with_map().markdown
    }

    pub fn to_markdown_with_map(&self) -> MarkdownProjection {
        self.project_markdown(false)
    }

    /// Projects blocks to Markdown with plain inline text (stripping inline style markers)
    /// so key-value pairs, numbers, and formulas remain recognizable regardless of visual formatting.
    pub fn to_eval_markdown_with_map(&self) -> MarkdownProjection {
        self.project_markdown(true)
    }

    fn project_markdown(&self, plain_inline: bool) -> MarkdownProjection {
        let mut markdown = String::new();
        let mut spans = Vec::with_capacity(self.blocks.len());
        let mut line_cursor = 0usize;
        let mut numbered_counters: Vec<usize> = vec![0; (MAX_BLOCK_INDENT as usize) + 1];
        let fmt_runs = |runs: &[TextRun]| {
            if plain_inline {
                runs_plain_text(runs)
            } else {
                runs_to_markdown(runs)
            }
        };

        for (block_index, block) in self.blocks.iter().enumerate() {
            if !matches!(block.kind, BlockKind::NumberedList { .. }) {
                numbered_counters.fill(0);
            }
            let rendered = match &block.kind {
                BlockKind::Paragraph { runs } => Some(fmt_runs(runs)),
                BlockKind::Heading { level, runs } => {
                    let hashes = "#".repeat((*level).clamp(1, 6) as usize);
                    Some(format!("{hashes} {}", fmt_runs(runs)))
                }
                BlockKind::BulletedList { runs, indent } => {
                    let pad = "  ".repeat((*indent).min(MAX_BLOCK_INDENT) as usize);
                    Some(format!("{pad}- {}", fmt_runs(runs)))
                }
                BlockKind::NumberedList { runs, indent } => {
                    let level = (*indent).min(MAX_BLOCK_INDENT) as usize;
                    numbered_counters[level] += 1;
                    for lower in &mut numbered_counters[level + 1..] {
                        *lower = 0;
                    }
                    let pad = "  ".repeat(level);
                    Some(format!(
                        "{pad}{}. {}",
                        numbered_counters[level],
                        fmt_runs(runs)
                    ))
                }
                BlockKind::Checklist {
                    checked,
                    runs,
                    indent,
                } => {
                    let pad = "  ".repeat((*indent).min(MAX_BLOCK_INDENT) as usize);
                    let mark = if *checked { "x" } else { " " };
                    Some(format!("{pad}- [{mark}] {}", fmt_runs(runs)))
                }
                BlockKind::Quote { runs } => {
                    let content = fmt_runs(runs);
                    let quoted = content
                        .split('\n')
                        .map(|line| format!("> {line}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    Some(quoted)
                }
                BlockKind::Code { language, code } => {
                    Some(format!("```{language}\n{code}\n```"))
                }
                BlockKind::Divider => Some("---".to_owned()),
                BlockKind::Table { headers, rows } => {
                    let mut lines = Vec::with_capacity(rows.len() + 2);
                    lines.push(format!("| {} |", headers.join(" | ")));
                    let sep = headers
                        .iter()
                        .map(|_| "---")
                        .collect::<Vec<_>>()
                        .join(" | ");
                    lines.push(format!("| {sep} |"));
                    for row in rows {
                        let mut padded = row.clone();
                        padded.resize(headers.len(), String::new());
                        lines.push(format!("| {} |", padded.join(" | ")));
                    }
                    Some(lines.join("\n"))
                }
                BlockKind::View { .. } => None,
            };

            let Some(chunk) = rendered else {
                spans.push(BlockLineSpan {
                    block_id: block.id,
                    block_index,
                    lines: line_cursor..line_cursor,
                    bytes: markdown.len()..markdown.len(),
                });
                continue;
            };

            if !markdown.is_empty() {
                markdown.push('\n');
            }
            let byte_start = markdown.len();
            markdown.push_str(&chunk);
            let byte_end = markdown.len();
            // Leading empty blocks emit no Markdown line.
            let line_count =
                chunk.bytes().filter(|&b| b == b'\n').count() + usize::from(!markdown.is_empty());
            spans.push(BlockLineSpan {
                block_id: block.id,
                block_index,
                lines: line_cursor..line_cursor + line_count,
                bytes: byte_start..byte_end,
            });
            line_cursor += line_count;
        }

        MarkdownProjection { markdown, spans }
    }

    pub fn from_markdown(markdown: &str) -> Self {
        if markdown.is_empty() {
            return Self::empty();
        }
        let lines: Vec<&str> = markdown.lines().collect();
        let mut blocks = Vec::new();
        let mut idx = 0;

        while idx < lines.len() {
            let line = lines[idx];
            let trimmed = line.trim();

            // Fenced code block
            if let Some(fence_rest) = trimmed.strip_prefix("```") {
                let language = fence_rest.trim().to_owned();
                let mut code_lines = Vec::new();
                idx += 1;
                while idx < lines.len() {
                    if lines[idx].trim().starts_with("```") {
                        idx += 1;
                        break;
                    }
                    code_lines.push(lines[idx]);
                    idx += 1;
                }
                blocks.push(Block::code(language, code_lines.join("\n")));
                continue;
            }

            // Markdown table (header + separator row)
            if idx + 1 < lines.len() && is_table_row(line) && is_table_separator(lines[idx + 1]) {
                let headers = parse_table_row(line);
                let col_count = headers.len().max(1);
                idx += 2;
                let mut rows = Vec::new();
                while idx < lines.len() && is_table_row(lines[idx]) {
                    let mut row = parse_table_row(lines[idx]);
                    row.resize(col_count, String::new());
                    rows.push(row);
                    idx += 1;
                }
                blocks.push(Block::table(headers, rows));
                continue;
            }

            // Divider
            if matches!(trimmed, "---" | "***" | "___") {
                blocks.push(Block::divider());
                idx += 1;
                continue;
            }

            // Heading
            if let Some((level, body)) = parse_heading_line(trimmed) {
                blocks.push(Block {
                    id: BlockId::new(),
                    kind: BlockKind::Heading {
                        level,
                        runs: parse_inline_markdown(body),
                    },
                    color: None,
                });
                idx += 1;
                continue;
            }

            // Quote
            if let Some(quoted) = trimmed.strip_prefix("> ") {
                blocks.push(Block {
                    id: BlockId::new(),
                    kind: BlockKind::Quote {
                        runs: parse_inline_markdown(quoted),
                    },
                    color: None,
                });
                idx += 1;
                continue;
            }
            if trimmed == ">" {
                blocks.push(Block::quote(""));
                idx += 1;
                continue;
            }

            // Checklist & Bulleted list
            let leading_spaces = line
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .map(|b| if b == b'\t' { 2 } else { 1 })
                .sum::<usize>();
            let indent = ((leading_spaces / 2) as u8).min(MAX_BLOCK_INDENT);
            let rest = line.trim_start_matches([' ', '\t']);

            if let Some(after_bullet) = rest
                .strip_prefix("- ")
                .or_else(|| rest.strip_prefix("* "))
                .or_else(|| rest.strip_prefix("+ "))
            {
                if let Some(body) = after_bullet
                    .strip_prefix("[ ] ")
                    .or_else(|| (after_bullet == "[ ]").then_some(""))
                {
                    blocks.push(Block {
                        id: BlockId::new(),
                        kind: BlockKind::Checklist {
                            checked: false,
                            runs: parse_inline_markdown(body),
                            indent,
                        },
                        color: None,
                    });
                    idx += 1;
                    continue;
                }
                if let Some(body) = after_bullet
                    .strip_prefix("[x] ")
                    .or_else(|| after_bullet.strip_prefix("[X] "))
                    .or_else(|| matches!(after_bullet, "[x]" | "[X]").then_some(""))
                {
                    blocks.push(Block {
                        id: BlockId::new(),
                        kind: BlockKind::Checklist {
                            checked: true,
                            runs: parse_inline_markdown(body),
                            indent,
                        },
                        color: None,
                    });
                    idx += 1;
                    continue;
                }
                blocks.push(Block {
                    id: BlockId::new(),
                    kind: BlockKind::BulletedList {
                        runs: parse_inline_markdown(after_bullet),
                        indent,
                    },
                    color: None,
                });
                idx += 1;
                continue;
            }

            // Numbered list
            if let Some(body) = parse_numbered_list_line(rest) {
                blocks.push(Block {
                    id: BlockId::new(),
                    kind: BlockKind::NumberedList {
                        runs: parse_inline_markdown(body),
                        indent,
                    },
                    color: None,
                });
                idx += 1;
                continue;
            }

            // Default: Paragraph
            blocks.push(Block {
                id: BlockId::new(),
                kind: BlockKind::Paragraph {
                    runs: parse_inline_markdown(line),
                },
                color: None,
            });
            idx += 1;
        }

        if blocks.is_empty() {
            return Self::empty();
        }
        Self {
            version: BLOCK_DOCUMENT_VERSION,
            blocks,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DocumentHistory {
    undo_stack: Vec<BlockDocument>,
    redo_stack: Vec<BlockDocument>,
    limit: usize,
}

impl Default for DocumentHistory {
    fn default() -> Self {
        Self::new(100)
    }
}

impl DocumentHistory {
    pub fn new(limit: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            limit: limit.max(1),
        }
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn push_before_edit(&mut self, snapshot: BlockDocument) {
        if self.undo_stack.last() == Some(&snapshot) {
            return;
        }
        self.undo_stack.push(snapshot);
        if self.undo_stack.len() > self.limit {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self, current: BlockDocument) -> Option<BlockDocument> {
        let prev = self.undo_stack.pop()?;
        self.redo_stack.push(current);
        Some(prev)
    }

    pub fn redo(&mut self, current: BlockDocument) -> Option<BlockDocument> {
        let next = self.redo_stack.pop()?;
        self.undo_stack.push(current);
        Some(next)
    }
}

pub fn runs_plain_text(runs: &[TextRun]) -> String {
    let mut out = String::new();
    for run in runs {
        out.push_str(&run.text);
    }
    out
}

pub fn normalize_runs(runs: Vec<TextRun>) -> Vec<TextRun> {
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    for run in runs {
        if run.text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.marks == run.marks
        {
            last.text.push_str(&run.text);
            continue;
        }
        out.push(run);
    }
    out
}

pub fn clamp_char_boundary(text: &str, mut byte_offset: usize) -> usize {
    byte_offset = byte_offset.min(text.len());
    while byte_offset > 0 && !text.is_char_boundary(byte_offset) {
        byte_offset -= 1;
    }
    byte_offset
}

pub fn split_runs_at(runs: &[TextRun], byte_offset: usize) -> (Vec<TextRun>, Vec<TextRun>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut cursor = 0usize;

    for run in runs {
        let run_len = run.text.len();
        let run_end = cursor + run_len;
        if run_end <= byte_offset {
            left.push(run.clone());
        } else if cursor >= byte_offset {
            right.push(run.clone());
        } else {
            let local = clamp_char_boundary(&run.text, byte_offset - cursor);
            if local > 0 {
                left.push(TextRun::styled(&run.text[..local], run.marks.clone()));
            }
            if local < run_len {
                right.push(TextRun::styled(&run.text[local..], run.marks.clone()));
            }
        }
        cursor = run_end;
    }

    (normalize_runs(left), normalize_runs(right))
}

pub fn apply_mark_to_range(
    runs: &[TextRun],
    byte_range: Range<usize>,
    action: MarkAction,
) -> Vec<TextRun> {
    let plain = runs_plain_text(runs);
    let start = clamp_char_boundary(&plain, byte_range.start);
    let end = clamp_char_boundary(&plain, byte_range.end);
    if start >= end {
        return runs.to_vec();
    }

    let (before, rest) = split_runs_at(runs, start);
    let (mut middle, after) = split_runs_at(&rest, end - start);

    let all_have = |pred: fn(&TextMarks) -> bool| {
        !middle.is_empty() && middle.iter().all(|run| pred(&run.marks))
    };

    match action {
        MarkAction::ToggleBold => {
            let target = !all_have(|m| m.bold);
            for run in &mut middle {
                run.marks.bold = target;
            }
        }
        MarkAction::ToggleItalic => {
            let target = !all_have(|m| m.italic);
            for run in &mut middle {
                run.marks.italic = target;
            }
        }
        MarkAction::ToggleUnderline => {
            let target = !all_have(|m| m.underline);
            for run in &mut middle {
                run.marks.underline = target;
            }
        }
        MarkAction::ToggleStrikethrough => {
            let target = !all_have(|m| m.strikethrough);
            for run in &mut middle {
                run.marks.strikethrough = target;
            }
        }
        MarkAction::ToggleCode => {
            let target = !all_have(|m| m.code);
            for run in &mut middle {
                run.marks.code = target;
            }
        }
        MarkAction::SetColor(color) => {
            let normalized = color.filter(|c| *c != TextColor::Default);
            for run in &mut middle {
                run.marks.color = normalized;
            }
        }
        MarkAction::SetBackground(color) => {
            let normalized = color.filter(|c| *c != TextColor::Default);
            for run in &mut middle {
                run.marks.background = normalized;
            }
        }
        MarkAction::SetLink(url) => {
            let normalized = url.filter(|u| !u.trim().is_empty());
            for run in &mut middle {
                run.marks.link = normalized.clone();
            }
        }
    }

    let mut combined = before;
    combined.extend(middle);
    combined.extend(after);
    normalize_runs(combined)
}

/// Updates plain text while preserving inline marks on unchanged prefix/suffix regions.
pub fn update_plain_text_preserving_marks(old_runs: &[TextRun], new_text: &str) -> Vec<TextRun> {
    if new_text.is_empty() {
        return Vec::new();
    }
    if old_runs.is_empty() || old_runs.iter().all(|r| r.marks.is_plain()) {
        return vec![TextRun::plain(new_text)];
    }
    let old_text = runs_plain_text(old_runs);
    if old_text == new_text {
        return old_runs.to_vec();
    }

    // Find longest common prefix on char boundaries.
    let mut prefix = 0usize;
    for (a, b) in old_text.chars().zip(new_text.chars()) {
        if a != b {
            break;
        }
        prefix += a.len_utf8();
    }

    // Find longest common suffix without overlapping prefix.
    let old_tail = &old_text[prefix..];
    let new_tail = &new_text[prefix..];
    let mut suffix = 0usize;
    for (a, b) in old_tail.chars().rev().zip(new_tail.chars().rev()) {
        if a != b {
            break;
        }
        suffix += a.len_utf8();
    }

    let old_mid_end = old_text.len() - suffix;
    let new_mid_end = new_text.len() - suffix;
    let inserted = &new_text[prefix..new_mid_end];

    let (left_runs, _) = split_runs_at(old_runs, prefix);
    let (_, right_runs) = split_runs_at(old_runs, old_mid_end);

    let insert_marks = left_runs
        .last()
        .map(|run| run.marks.clone())
        .or_else(|| right_runs.first().map(|run| run.marks.clone()))
        .unwrap_or_default();

    let mut out = left_runs;
    if !inserted.is_empty() {
        out.push(TextRun::styled(inserted, insert_marks));
    }
    out.extend(right_runs);
    normalize_runs(out)
}

pub fn parse_inline_markdown(input: &str) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    let mut plain_start = 0usize;

    let flush_plain = |runs: &mut Vec<TextRun>, start: usize, end: usize| {
        if start < end {
            runs.push(TextRun::plain(&input[start..end]));
        }
    };

    while idx < bytes.len() {
        // Bold **text**
        if input[idx..].starts_with("**")
            && let Some(end_rel) = input[idx + 2..].find("**")
            && end_rel > 0
        {
            flush_plain(&mut runs, plain_start, idx);
            let mut marks = TextMarks::default();
            marks.bold = true;
            runs.push(TextRun::styled(&input[idx + 2..idx + 2 + end_rel], marks));
            idx += 4 + end_rel;
            plain_start = idx;
            continue;
        }

        // Strikethrough ~~text~~
        if input[idx..].starts_with("~~")
            && let Some(end_rel) = input[idx + 2..].find("~~")
            && end_rel > 0
        {
            flush_plain(&mut runs, plain_start, idx);
            let mut marks = TextMarks::default();
            marks.strikethrough = true;
            runs.push(TextRun::styled(&input[idx + 2..idx + 2 + end_rel], marks));
            idx += 4 + end_rel;
            plain_start = idx;
            continue;
        }

        // Underline <u>text</u>
        if input[idx..].starts_with("<u>")
            && let Some(end_rel) = input[idx + 3..].find("</u>")
            && end_rel > 0
        {
            flush_plain(&mut runs, plain_start, idx);
            let mut marks = TextMarks::default();
            marks.underline = true;
            runs.push(TextRun::styled(&input[idx + 3..idx + 3 + end_rel], marks));
            idx += 7 + end_rel;
            plain_start = idx;
            continue;
        }

        // Inline code `text`
        if bytes[idx] == b'`'
            && let Some(end_rel) = input[idx + 1..].find('`')
            && end_rel > 0
        {
            flush_plain(&mut runs, plain_start, idx);
            let mut marks = TextMarks::default();
            marks.code = true;
            runs.push(TextRun::styled(&input[idx + 1..idx + 1 + end_rel], marks));
            idx += 2 + end_rel;
            plain_start = idx;
            continue;
        }

        // Italic *text* (not **)
        if bytes[idx] == b'*'
            && !input[idx..].starts_with("**")
            && let Some(end_rel) = input[idx + 1..].find('*')
            && end_rel > 0
        {
            flush_plain(&mut runs, plain_start, idx);
            let mut marks = TextMarks::default();
            marks.italic = true;
            runs.push(TextRun::styled(&input[idx + 1..idx + 1 + end_rel], marks));
            idx += 2 + end_rel;
            plain_start = idx;
            continue;
        }

        // Link [label](url)
        if bytes[idx] == b'['
            && let Some(close_bracket) = input[idx + 1..].find("](")
            && let Some(close_paren) = input[idx + 1 + close_bracket + 2..].find(')')
        {
            let label = &input[idx + 1..idx + 1 + close_bracket];
            let url = &input[idx + 1 + close_bracket + 2..idx + 1 + close_bracket + 2 + close_paren];
            if !label.is_empty() && !url.is_empty() {
                flush_plain(&mut runs, plain_start, idx);
                let mut marks = TextMarks::default();
                marks.link = Some(url.to_owned());
                runs.push(TextRun::styled(label, marks));
                idx += 1 + close_bracket + 2 + close_paren + 1;
                plain_start = idx;
                continue;
            }
        }

        let ch_len = input[idx..].chars().next().map_or(1, char::len_utf8);
        idx += ch_len;
    }

    flush_plain(&mut runs, plain_start, input.len());
    normalize_runs(runs)
}

pub fn runs_to_markdown(runs: &[TextRun]) -> String {
    let mut out = String::new();
    for run in runs {
        let mut segment = run.text.clone();
        if run.marks.code {
            segment = format!("`{segment}`");
        } else {
            if run.marks.bold {
                segment = format!("**{segment}**");
            }
            if run.marks.italic {
                segment = format!("*{segment}*");
            }
            if run.marks.strikethrough {
                segment = format!("~~{segment}~~");
            }
            if run.marks.underline {
                segment = format!("<u>{segment}</u>");
            }
            if let Some(url) = &run.marks.link {
                segment = format!("[{segment}]({url})");
            }
        }
        out.push_str(&segment);
    }
    out
}

fn parse_heading_line(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = trimmed[hashes..].strip_prefix(' ')?;
        Some((hashes as u8, rest))
    } else {
        None
    }
}

fn parse_numbered_list_line(rest: &str) -> Option<&str> {
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = rest[digits..].strip_prefix(['.', ')'])?;
        after.strip_prefix(' ')
    } else {
        None
    }
}

fn is_table_row(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.contains('|') && trimmed.split('|').count() >= 2
}

fn is_table_separator(line: &str) -> bool {
    let cells = parse_table_row(line);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let stripped = cell.trim().trim_matches(':');
            !stripped.is_empty() && stripped.bytes().all(|b| b == b'-')
        })
}

fn parse_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed.strip_prefix('|').unwrap_or(trimmed));
    inner
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_empty_blocks_keep_calculation_line_aligned() {
        let doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![Block::paragraph(""), Block::paragraph("2 + 2 =")],
        };
        for projection in [doc.to_markdown_with_map(), doc.to_eval_markdown_with_map()] {
            assert_eq!(projection.markdown, "2 + 2 =");
            assert_eq!(projection.block_for_line(0), Some(doc.blocks[1].id));
        }
    }

    #[test]
    fn converting_and_moving_blocks_preserves_stable_ids() {
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::paragraph("Title"),
                Block::paragraph("Servings: 4"),
                Block::paragraph("Flour: 500 g"),
            ],
        };
        let ids: Vec<BlockId> = doc.blocks.iter().map(|b| b.id).collect();
        assert!(doc.convert_blocks(&[ids[0]], BlockConversion::Heading(1)));
        assert_eq!(doc.blocks[0].id, ids[0]);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Heading { level: 1, .. }));

        assert!(doc.move_blocks(&[ids[2]], 0));
        assert_eq!(doc.blocks[0].id, ids[2]);
        assert_eq!(doc.blocks[1].id, ids[0]);
        assert_eq!(doc.blocks[2].id, ids[1]);
    }

    #[test]
    fn duplicating_blocks_assigns_fresh_ids_and_moving_group_is_atomic() {
        let mut doc = BlockDocument::from_markdown("# Pizza\nServings: 4\nFlour: 500 g\nWater: 325 g");
        let mut history = DocumentHistory::default();
        let group = vec![doc.blocks[1].id, doc.blocks[2].id];

        history.push_before_edit(doc.clone());
        let dup_ids = doc.duplicate_blocks(&group);
        assert_eq!(dup_ids.len(), 2);
        assert_ne!(dup_ids[0], group[0]);
        assert_ne!(dup_ids[1], group[1]);
        assert_eq!(doc.blocks.len(), 6);

        let restored = history.undo(doc.clone()).expect("undo should restore");
        assert_eq!(restored.blocks.len(), 4);
    }

    #[test]
    fn inline_marks_toggle_and_preserve_on_text_edits() {
        let mut doc = BlockDocument::empty();
        let id = doc.blocks[0].id;
        doc.get_mut(id).unwrap().set_plain_text("Hello world");
        assert!(doc.apply_mark(id, 0..5, MarkAction::ToggleBold));
        assert!(doc.apply_mark(id, 6..11, MarkAction::ToggleUnderline));
        assert!(doc.apply_mark(id, 6..11, MarkAction::SetColor(Some(TextColor::Blue))));

        let block = doc.get_mut(id).unwrap();
        assert!(block.set_plain_text("Hello! world"));
        let runs = block.runs().unwrap();
        assert_eq!(runs[0].text, "Hello!");
        assert!(runs[0].marks.bold);
        assert_eq!(runs[2].text, "world");
        assert!(runs[2].marks.underline);
        assert_eq!(runs[2].marks.color, Some(TextColor::Blue));
    }

    #[test]
    fn ephemeral_views_are_stripped_on_persist_while_pinned_views_remain() {
        let mut doc = BlockDocument::from_markdown("Servings: 4");
        let pinned_id = ViewSpecId::from_u128(1);
        let ephemeral_id = ViewSpecId::from_u128(2);
        doc.upsert_view_block(pinned_id, false, None);
        doc.upsert_view_block(ephemeral_id, true, None);
        assert_eq!(doc.blocks.len(), 3);

        let persisted = doc.without_ephemeral_views();
        assert_eq!(persisted.blocks.len(), 2);
        assert!(persisted.view_block_id(pinned_id).is_some());
        assert!(persisted.view_block_id(ephemeral_id).is_none());
    }

    #[test]
    fn markdown_roundtrip_and_projection_map() {
        let md = "# Pizza\n- [ ] Mix dough\n- [x] Rest\n| Item | Grams |\n| --- | --- |\n| Flour | 500 |\n```js\n1 + 1\n```";
        let doc = BlockDocument::from_markdown(md);
        assert_eq!(doc.blocks.len(), 5);
        let proj = doc.to_markdown_with_map();
        assert_eq!(proj.block_for_line(0), Some(doc.blocks[0].id));
        assert_eq!(proj.block_for_line(1), Some(doc.blocks[1].id));
        assert_eq!(proj.block_for_line(2), Some(doc.blocks[2].id));
        assert_eq!(proj.block_for_line(4), Some(doc.blocks[3].id));
        assert!(proj.markdown.contains("| Flour | 500 |"));
    }
}
