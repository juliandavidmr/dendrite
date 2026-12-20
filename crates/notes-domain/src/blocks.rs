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
    /// `==highlight==`: amber background on, or off when the whole range already has one.
    ToggleHighlight,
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
    Callout,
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
    /// Obsidian callout (`> [!note] text`), Notion's callout block.
    Callout {
        #[serde(default = "default_callout")]
        callout: String,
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
    /// An image kept byte-for-byte in the asset store. Resizing only changes how wide it is
    /// drawn; the stored original is never re-encoded or resampled.
    Image {
        /// Lowercase hex SHA-256 of the original bytes (the asset store key).
        asset: String,
        /// File extension of the original format: `png`, `jpg`, `webp`, `gif`, `svg`…
        format: String,
        #[serde(default)]
        alt: String,
        /// Display width as a percentage of the text column; `None` draws at natural size,
        /// capped to the column.
        #[serde(default)]
        width_pct: Option<u8>,
    },
}

pub const MIN_IMAGE_WIDTH_PCT: u8 = 10;
pub const MAX_IMAGE_WIDTH_PCT: u8 = 100;
/// Internal Markdown scheme for asset references: `![alt](dendrite-asset:<sha256>.<ext>)`.
pub const ASSET_URL_SCHEME: &str = "dendrite-asset:";

fn default_callout() -> String {
    "note".to_owned()
}

/// Clamps a requested display width to the supported range.
pub fn clamp_image_width_pct(pct: u8) -> u8 {
    pct.clamp(MIN_IMAGE_WIDTH_PCT, MAX_IMAGE_WIDTH_PCT)
}

/// Whether `asset` is a lowercase hex SHA-256, the only form the asset store accepts.
pub fn is_asset_hash(asset: &str) -> bool {
    asset.len() == 64
        && asset
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_image_format(format: &str) -> bool {
    !format.is_empty() && format.len() <= 5 && format.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Relative path of an exported asset, next to the exported Markdown file.
pub fn portable_asset_path(asset: &str, format: &str) -> String {
    format!("assets/{asset}.{format}")
}

fn escape_image_alt(alt: &str) -> String {
    alt.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('\n', " ")
}

fn unescape_image_alt(alt: &str) -> String {
    let mut out = String::with_capacity(alt.len());
    let mut chars = alt.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn image_markdown_line(asset: &str, format: &str, alt: &str, width_pct: Option<u8>) -> String {
    let width = width_pct
        .map(|pct| format!("#w={}", clamp_image_width_pct(pct)))
        .unwrap_or_default();
    format!(
        "![{}]({ASSET_URL_SCHEME}{asset}.{format}{width})",
        escape_image_alt(alt)
    )
}

/// Parses a whole line `![alt](dendrite-asset:<sha256>.<ext>[#w=NN])` into an image block.
fn parse_image_line(line: &str) -> Option<Block> {
    let rest = line.strip_prefix("![")?;
    // The alt text ends at the first unescaped `](`.
    let bytes = rest.as_bytes();
    let mut i = 0;
    let close = loop {
        match bytes.get(i)? {
            b'\\' => i += 2,
            b']' if bytes.get(i + 1) == Some(&b'(') => break i,
            _ => i += 1,
        }
    };
    let alt = unescape_image_alt(&rest[..close]);
    let target = rest[close + 2..].strip_suffix(')')?;
    let target = target.strip_prefix(ASSET_URL_SCHEME)?;
    let (file, width) = match target.split_once("#w=") {
        Some((file, width)) => (file, Some(clamp_image_width_pct(width.parse().ok()?))),
        None => (target, None),
    };
    let (asset, format) = file.split_once('.')?;
    if !is_asset_hash(asset) || !is_image_format(format) {
        return None;
    }
    let mut block = Block::image(asset, format.to_ascii_lowercase(), alt);
    if let BlockKind::Image { width_pct, .. } = &mut block.kind {
        *width_pct = width;
    }
    Some(block)
}

/// Parses `[!type] rest` (the part after `> `) into a callout type and its text.
fn parse_callout_marker(quoted: &str) -> Option<(String, &str)> {
    let rest = quoted.strip_prefix("[!")?;
    let end = rest.find(']')?;
    let kind = rest[..end].trim().to_ascii_lowercase();
    if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    // Obsidian's foldable markers `[!note]-` / `[!note]+` have no Dendrite equivalent yet.
    let body = rest[end + 1..].trim_start_matches(['-', '+']).trim_start();
    Some((kind, body))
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

    pub fn callout(callout: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Callout {
                callout: callout.into(),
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

    pub fn image(
        asset: impl Into<String>,
        format: impl Into<String>,
        alt: impl Into<String>,
    ) -> Self {
        Self {
            id: BlockId::new(),
            kind: BlockKind::Image {
                asset: asset.into(),
                format: format.into(),
                alt: alt.into(),
                width_pct: None,
            },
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
            | BlockKind::Quote { runs }
            | BlockKind::Callout { runs, .. } => Some(runs),
            BlockKind::Code { .. }
            | BlockKind::Divider
            | BlockKind::Table { .. }
            | BlockKind::View { .. }
            | BlockKind::Image { .. } => None,
        }
    }

    pub fn runs_mut(&mut self) -> Option<&mut Vec<TextRun>> {
        match &mut self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs }
            | BlockKind::Callout { runs, .. } => Some(runs),
            BlockKind::Code { .. }
            | BlockKind::Divider
            | BlockKind::Table { .. }
            | BlockKind::View { .. }
            | BlockKind::Image { .. } => None,
        }
    }

    pub fn plain_text(&self) -> String {
        match &self.kind {
            BlockKind::Paragraph { runs }
            | BlockKind::Heading { runs, .. }
            | BlockKind::BulletedList { runs, .. }
            | BlockKind::NumberedList { runs, .. }
            | BlockKind::Checklist { runs, .. }
            | BlockKind::Quote { runs }
            | BlockKind::Callout { runs, .. } => runs_plain_text(runs),
            BlockKind::Code { code, .. } => code.clone(),
            BlockKind::Divider | BlockKind::View { .. } => String::new(),
            BlockKind::Image { alt, .. } => alt.clone(),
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
            | BlockKind::Quote { runs }
            | BlockKind::Callout { runs, .. } => {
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
            BlockKind::Divider
            | BlockKind::Table { .. }
            | BlockKind::View { .. }
            | BlockKind::Image { .. } => false,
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
            | BlockKind::Quote { runs }
            | BlockKind::Callout { runs, .. } => (runs.clone(), runs_plain_text(runs)),
            BlockKind::Code { code, .. } => (
                normalize_runs(vec![TextRun::plain(code.clone())]),
                code.clone(),
            ),
            BlockKind::Divider
            | BlockKind::Table { .. }
            | BlockKind::View { .. }
            | BlockKind::Image { .. } => {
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
            BlockConversion::Callout => BlockKind::Callout {
                callout: match &self.kind {
                    BlockKind::Callout { callout, .. } => callout.clone(),
                    _ => default_callout(),
                },
                runs,
            },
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
        // A list item can be nested at most one level deeper than the list item above it.
        let mut previous_list_indent: Option<u8> = None;
        for block in &mut self.blocks {
            let is_list = matches!(
                block.kind,
                BlockKind::BulletedList { .. }
                    | BlockKind::NumberedList { .. }
                    | BlockKind::Checklist { .. }
            );
            if !ids.contains(&block.id) {
                previous_list_indent = is_list.then(|| block.indent());
                continue;
            }
            let max_indent = previous_list_indent
                .map_or(0, |indent| indent.saturating_add(1))
                .min(MAX_BLOCK_INDENT);
            match &mut block.kind {
                BlockKind::BulletedList { indent, .. }
                | BlockKind::NumberedList { indent, .. }
                | BlockKind::Checklist { indent, .. } => {
                    let next = if delta > 0 {
                        indent
                            .saturating_add(delta as u8)
                            .min(max_indent.max(*indent))
                    } else {
                        indent.saturating_sub(delta.unsigned_abs())
                    };
                    previous_list_indent = Some(next);
                    if next != *indent {
                        *indent = next;
                        changed = true;
                    }
                }
                _ => previous_list_indent = None,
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

        // Pressing Enter on an empty nested list item outdents it first; at the top level an
        // empty list/checklist/quote item exits back to a Paragraph.
        if plain.is_empty()
            && matches!(
                block.kind,
                BlockKind::BulletedList { .. }
                    | BlockKind::NumberedList { .. }
                    | BlockKind::Checklist { .. }
                    | BlockKind::Quote { .. }
                    | BlockKind::Callout { .. }
            )
        {
            if block.indent() > 0 {
                self.indent_blocks(&[id], -1);
            } else {
                self.blocks[idx].kind = BlockKind::Paragraph { runs: Vec::new() };
            }
            return Some(id);
        }

        let offset = clamp_char_boundary(&plain, byte_offset);
        // Enter at the very start of a non-empty block inserts an empty block above and keeps
        // the original block (kind, checked state, id) intact, like Notion.
        if offset == 0 && !plain.is_empty() {
            let above_kind = match &block.kind {
                BlockKind::BulletedList { indent, .. } => BlockKind::BulletedList {
                    runs: Vec::new(),
                    indent: *indent,
                },
                BlockKind::NumberedList { indent, .. } => BlockKind::NumberedList {
                    runs: Vec::new(),
                    indent: *indent,
                },
                BlockKind::Checklist { indent, .. } => BlockKind::Checklist {
                    checked: false,
                    runs: Vec::new(),
                    indent: *indent,
                },
                BlockKind::Paragraph { .. }
                | BlockKind::Heading { .. }
                | BlockKind::Quote { .. }
                | BlockKind::Callout { .. } => BlockKind::Paragraph { runs: Vec::new() },
                _ => return None,
            };
            self.blocks.insert(
                idx,
                Block {
                    id: BlockId::new(),
                    kind: above_kind,
                    color: None,
                },
            );
            return Some(id);
        }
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
            BlockKind::Callout { .. } => BlockKind::Paragraph { runs: right_runs },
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
                | BlockKind::Callout { .. }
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
            // An empty paragraph after a code block, table or view is removed and focus moves
            // to the previous block (Notion selects it).
            if curr_runs.is_empty() {
                let prev_id = self.blocks[idx - 1].id;
                let prev_len = self.blocks[idx - 1].plain_text().len();
                self.blocks.remove(idx);
                return Some((prev_id, prev_len));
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

    /// Forward-delete at the end of a text block: joins the next text block into this one, or
    /// removes a following divider. Returns the block to focus and the caret offset.
    /// Applies [`link_wikilinks`] to every text block; returns true when any link was created.
    pub fn link_wikilinks(&mut self, resolve: &dyn Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        for block in &mut self.blocks {
            if let Some(runs) = block.runs_mut()
                && let Some(linked) = link_wikilinks(runs, resolve)
            {
                *runs = linked;
                changed = true;
            }
        }
        changed
    }

    pub fn merge_with_next(&mut self, id: BlockId) -> Option<(BlockId, usize)> {
        let idx = self.index_of(id)?;
        let join_offset = self.blocks[idx].runs()?.iter().map(|r| r.text.len()).sum();
        let next = self.blocks.get(idx + 1)?;
        if matches!(next.kind, BlockKind::Divider) {
            self.blocks.remove(idx + 1);
            return Some((id, join_offset));
        }
        let next_runs = next.runs()?.to_vec();
        if let Some(runs) = self.blocks[idx].runs_mut() {
            let mut merged = std::mem::take(runs);
            merged.extend(next_runs);
            *runs = normalize_runs(merged);
        }
        self.blocks.remove(idx + 1);
        Some((id, join_offset))
    }

    /// Display number for every block: `Some(n)` for numbered list items, `None` otherwise.
    /// Numbering continues across nested children and restarts after any non-list block or a
    /// different list type at the same depth.
    pub fn list_numbers(&self) -> Vec<Option<usize>> {
        let mut counters = vec![0usize; MAX_BLOCK_INDENT as usize + 1];
        self.blocks
            .iter()
            .map(|block| {
                let level = (block.indent().min(MAX_BLOCK_INDENT)) as usize;
                match &block.kind {
                    BlockKind::NumberedList { .. } => {
                        counters[level] += 1;
                        counters[level + 1..].fill(0);
                        Some(counters[level])
                    }
                    BlockKind::BulletedList { .. } | BlockKind::Checklist { .. } => {
                        counters[level..].fill(0);
                        None
                    }
                    _ => {
                        counters.fill(0);
                        None
                    }
                }
            })
            .collect()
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
        if let Some(existing) = self.blocks.iter_mut().find(
            |block| matches!(block.kind, BlockKind::View { view_id: id, .. } if id == view_id),
        ) {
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
        let Some(block) = self.blocks.iter_mut().find(
            |block| matches!(block.kind, BlockKind::View { view_id: id, .. } if id == view_id),
        ) else {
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
        self.blocks.retain(
            |block| !matches!(block.kind, BlockKind::View { view_id: id, .. } if id == view_id),
        );
        let changed = self.blocks.len() != before;
        self.ensure_non_empty();
        changed
    }

    /// Sets an image block's display width (`None` = natural size). Returns whether it changed.
    pub fn set_image_width(&mut self, id: BlockId, pct: Option<u8>) -> bool {
        let Some(BlockKind::Image { width_pct, .. }) = self.get_mut(id).map(|b| &mut b.kind) else {
            return false;
        };
        let next = pct.map(clamp_image_width_pct);
        if *width_pct == next {
            return false;
        }
        *width_pct = next;
        true
    }

    /// Asset hashes referenced by image blocks, in document order, without duplicates.
    pub fn image_assets(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for block in &self.blocks {
            if let BlockKind::Image { asset, .. } = &block.kind
                && !out.contains(asset)
            {
                out.push(asset.clone());
            }
        }
        out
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
        let numbers = self.list_numbers();
        let fmt_runs = |runs: &[TextRun]| {
            if plain_inline {
                runs_plain_text(runs)
            } else {
                runs_to_markdown(runs)
            }
        };

        for (block_index, block) in self.blocks.iter().enumerate() {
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
                    let pad = "  ".repeat(level);
                    Some(format!(
                        "{pad}{}. {}",
                        numbers[block_index].unwrap_or(1),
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
                BlockKind::Callout { callout, runs } => {
                    let content = fmt_runs(runs);
                    let mut lines = content.split('\n');
                    let first = lines.next().unwrap_or_default();
                    let mut out = format!("> [!{callout}] {first}").trim_end().to_owned();
                    for line in lines {
                        out.push_str(&format!("\n> {line}"));
                    }
                    Some(out)
                }
                BlockKind::Code { language, code } => Some(format!("```{language}\n{code}\n```")),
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
                // Evaluation sees no image line, so `![…](…)` is never read as prose.
                BlockKind::Image { .. } if plain_inline => None,
                BlockKind::Image {
                    asset,
                    format,
                    alt,
                    width_pct,
                } => Some(image_markdown_line(asset, format, alt, *width_pct)),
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

    /// Markdown for other apps (Obsidian, CommonMark): blocks that would otherwise merge
    /// (lists, quotes and tables followed by other content) are separated by a blank line,
    /// literal text is escaped and note links become `[[wikilinks]]`. Ephemeral views are
    /// omitted. Use [`BlockDocument::to_markdown`] for Dendrite's own line-stable projection.
    pub fn to_portable_markdown(&self, resolve_title: &dyn Fn(&str) -> Option<String>) -> String {
        #[derive(Clone, Copy, PartialEq)]
        enum Group {
            List,
            Quote,
            Table,
            Other,
        }
        let numbers = self.list_numbers();
        let runs = |runs: &[TextRun]| runs_to_portable_markdown(runs, resolve_title);
        let mut out = String::new();
        let mut previous: Option<(Group, bool)> = None;
        for (index, block) in self.blocks.iter().enumerate() {
            let pad = "  ".repeat(block.indent().min(MAX_BLOCK_INDENT) as usize);
            let (group, chunk) = match &block.kind {
                BlockKind::Paragraph { runs: r } => (
                    Group::Other,
                    runs(r)
                        .split('\n')
                        .map(|line| escape_line_start(line.to_owned()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                BlockKind::Heading { level, runs: r } => (
                    Group::Other,
                    format!("{} {}", "#".repeat((*level).clamp(1, 6) as usize), runs(r)),
                ),
                BlockKind::BulletedList { runs: r, .. } => {
                    (Group::List, format!("{pad}- {}", runs(r)))
                }
                BlockKind::NumberedList { runs: r, .. } => (
                    Group::List,
                    format!("{pad}{}. {}", numbers[index].unwrap_or(1), runs(r)),
                ),
                BlockKind::Checklist {
                    checked, runs: r, ..
                } => (
                    Group::List,
                    format!("{pad}- [{}] {}", if *checked { "x" } else { " " }, runs(r)),
                ),
                BlockKind::Callout { callout, runs: r } => (
                    Group::Quote,
                    std::iter::once(format!("> [!{callout}]"))
                        .chain(runs(r).split('\n').map(|line| {
                            if line.is_empty() {
                                ">".to_owned()
                            } else {
                                format!("> {line}")
                            }
                        }))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                BlockKind::Quote { runs: r } => (
                    Group::Quote,
                    runs(r)
                        .split('\n')
                        .map(|line| {
                            if line.is_empty() {
                                ">".to_owned()
                            } else {
                                format!("> {line}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                BlockKind::Code { language, code } => {
                    let fence = if code.contains("```") { "````" } else { "```" };
                    (Group::Other, format!("{fence}{language}\n{code}\n{fence}"))
                }
                BlockKind::Divider => (Group::Other, "---".to_owned()),
                BlockKind::Table { headers, rows } => {
                    let cell = |text: &str| text.replace('|', "\\|");
                    let mut lines = Vec::with_capacity(rows.len() + 2);
                    lines.push(format!(
                        "| {} |",
                        headers
                            .iter()
                            .map(|h| cell(h))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    ));
                    lines.push(format!(
                        "| {} |",
                        headers
                            .iter()
                            .map(|_| "---")
                            .collect::<Vec<_>>()
                            .join(" | ")
                    ));
                    for row in rows {
                        let mut padded: Vec<String> = row.iter().map(|c| cell(c)).collect();
                        padded.resize(headers.len(), String::new());
                        lines.push(format!("| {} |", padded.join(" | ")));
                    }
                    (Group::Table, lines.join("\n"))
                }
                BlockKind::View { .. } => continue,
                BlockKind::Image {
                    asset, format, alt, ..
                } => (
                    Group::Other,
                    format!(
                        "![{}]({})",
                        escape_image_alt(alt),
                        portable_asset_path(asset, format)
                    ),
                ),
            };
            let blank = chunk.trim().is_empty();
            if let Some((prev_group, prev_blank)) = previous {
                out.push('\n');
                // CommonMark lazy continuation would pull a following line into a list item,
                // quote or table, so every change of container gets a blank line.
                let needs_gap =
                    !prev_blank && !blank && (prev_group != group || group == Group::Table);
                if needs_gap {
                    out.push('\n');
                }
            }
            out.push_str(&chunk);
            previous = Some((group, blank));
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out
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

            // Image stored in the asset store: `![alt](dendrite-asset:<sha256>.<ext>)`.
            if let Some(image) = parse_image_line(trimmed) {
                blocks.push(image);
                idx += 1;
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

            // Callout: `> [!note] text`, optionally continued by `> more` lines.
            if let Some((callout, first)) = trimmed
                .strip_prefix("> ")
                .or_else(|| trimmed.strip_prefix('>'))
                .and_then(parse_callout_marker)
            {
                let mut body: Vec<&str> = Vec::new();
                if !first.is_empty() {
                    body.push(first);
                }
                idx += 1;
                while idx < lines.len() {
                    let next = lines[idx].trim_start();
                    let Some(rest) = next
                        .strip_prefix("> ")
                        .or_else(|| (next == ">").then_some(""))
                    else {
                        break;
                    };
                    if rest.starts_with("[!") {
                        break;
                    }
                    body.push(rest);
                    idx += 1;
                }
                blocks.push(Block {
                    id: BlockId::new(),
                    kind: BlockKind::Callout {
                        callout,
                        runs: parse_inline_markdown(&body.join("\n")),
                    },
                    color: None,
                });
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

    /// Steps back to the most recent snapshot that differs from `current`; snapshots taken
    /// before edits that turned out to be no-ops are skipped so Cmd+Z never appears dead.
    pub fn undo(&mut self, current: BlockDocument) -> Option<BlockDocument> {
        while let Some(prev) = self.undo_stack.pop() {
            if prev != current {
                self.redo_stack.push(current);
                return Some(prev);
            }
        }
        None
    }

    pub fn redo(&mut self, current: BlockDocument) -> Option<BlockDocument> {
        while let Some(next) = self.redo_stack.pop() {
            if next != current {
                self.undo_stack.push(current);
                return Some(next);
            }
        }
        None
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
        MarkAction::ToggleHighlight => {
            let target = (!all_have(|m| m.background.is_some())).then_some(TextColor::Amber);
            for run in &mut middle {
                run.marks.background = target;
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
    update_plain_text_with_boundary(old_runs, new_text, None)
}

/// Like [`update_plain_text_preserving_marks`], but text inserted exactly at `plain_at` is
/// plain: after an inline autoformat closes `**bold**`, the next keystrokes are not bold.
pub fn update_plain_text_with_boundary(
    old_runs: &[TextRun],
    new_text: &str,
    plain_at: Option<usize>,
) -> Vec<TextRun> {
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

    let mut insert_marks = left_runs
        .last()
        .map(|run| run.marks.clone())
        .or_else(|| right_runs.first().map(|run| run.marks.clone()))
        .unwrap_or_default();
    // Typing at the edge of a link does not extend it (Notion/Obsidian); typing inside does.
    if insert_marks.link.is_some()
        && right_runs.first().map(|run| &run.marks.link) != Some(&insert_marks.link)
        && left_runs.last().map(|run| &run.marks.link)
            != right_runs.first().map(|run| &run.marks.link)
    {
        insert_marks.link = None;
    }

    if plain_at == Some(prefix) {
        insert_marks = TextMarks::default();
    }

    let mut out = left_runs;
    if !inserted.is_empty() {
        out.push(TextRun::styled(inserted, insert_marks));
    }
    out.extend(right_runs);
    normalize_runs(out)
}

/// Inline Markdown autoformat (Notion/Obsidian live preview): when the text before `cursor`
/// just closed `**x**`, `*x*`, `_x_`, `` `x` ``, `~~x~~` or `==x==`, drops the markers and
/// applies the mark. Returns the new runs and caret offset.
pub fn autoformat_inline(runs: &[TextRun], cursor: usize) -> Option<(Vec<TextRun>, usize)> {
    let text = runs_plain_text(runs);
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let head = &text[..cursor];
    const MARKERS: [(&str, u8); 6] = [
        ("**", 0),
        ("~~", 1),
        ("==", 2),
        ("`", 3),
        ("*", 4),
        ("_", 5),
    ];
    for (marker, kind) in MARKERS {
        let Some(before_close) = head.strip_suffix(marker) else {
            continue;
        };
        let single = marker.len() == 1;
        // `**bold*` is not italic: the closing star belongs to a pending `**`.
        if single && marker != "`" && before_close.ends_with(marker) {
            continue;
        }
        let Some(open) = before_close.rfind(marker) else {
            continue;
        };
        if single && marker != "`" && before_close[..open].ends_with(marker) {
            continue;
        }
        let content = &before_close[open + marker.len()..];
        if content.is_empty()
            || content.starts_with(char::is_whitespace)
            || content.ends_with(char::is_whitespace)
            || (marker != "`" && content.contains('`'))
        {
            continue;
        }
        // snake_case and 2*3*4 are not formatting.
        if (marker == "_" || marker == "*")
            && before_close[..open]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            continue;
        }
        let content_start = open + marker.len();
        let content_end = before_close.len();
        // Never format across text that is already inline code.
        let (_, from_open) = split_runs_at(runs, open);
        let (span, _) = split_runs_at(&from_open, cursor - open);
        if span.iter().any(|run| run.marks.code) {
            continue;
        }
        let (before, rest) = split_runs_at(runs, open);
        let (_, rest) = split_runs_at(&rest, content_start - open);
        let (middle, rest) = split_runs_at(&rest, content_end - content_start);
        let (_, after) = split_runs_at(&rest, marker.len());
        let mut combined = before;
        combined.extend(middle);
        combined.extend(after);
        let combined = normalize_runs(combined);
        let range = open..open + content.len();
        let action = match kind {
            0 => MarkAction::ToggleBold,
            1 => MarkAction::ToggleStrikethrough,
            2 => MarkAction::ToggleHighlight,
            3 => MarkAction::ToggleCode,
            _ => MarkAction::ToggleItalic,
        };
        let formatted = apply_mark_to_range(&combined, range.clone(), action);
        return Some((formatted, range.end));
    }
    None
}

/// Emphasised text may not start or end with whitespace (CommonMark flanking), so arithmetic
/// such as `55 * nights * travelers` keeps its asterisks instead of turning italic.
fn is_flanked(inner: &str) -> bool {
    !inner.starts_with(char::is_whitespace) && !inner.ends_with(char::is_whitespace)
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
        // Backslash escape \X for ASCII punctuation keeps X literal.
        if bytes[idx] == b'\\' && bytes.get(idx + 1).is_some_and(u8::is_ascii_punctuation) {
            flush_plain(&mut runs, plain_start, idx);
            runs.push(TextRun::plain(&input[idx + 1..idx + 2]));
            idx += 2;
            plain_start = idx;
            continue;
        }

        // Highlight ==text== (Obsidian); the marked text may not start or end with a space.
        if input[idx..].starts_with("==")
            && let Some(end_rel) = input[idx + 2..].find("==")
            && end_rel > 0
            && !input[idx + 2..idx + 2 + end_rel].starts_with(char::is_whitespace)
            && !input[idx + 2..idx + 2 + end_rel].ends_with(char::is_whitespace)
        {
            flush_plain(&mut runs, plain_start, idx);
            let mut marks = TextMarks::default();
            marks.background = Some(TextColor::Amber);
            runs.push(TextRun::styled(&input[idx + 2..idx + 2 + end_rel], marks));
            idx += 4 + end_rel;
            plain_start = idx;
            continue;
        }

        // Bold **text**
        if input[idx..].starts_with("**")
            && let Some(end_rel) = input[idx + 2..].find("**")
            && end_rel > 0
            && is_flanked(&input[idx + 2..idx + 2 + end_rel])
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
            && is_flanked(&input[idx + 1..idx + 1 + end_rel])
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
            let url =
                &input[idx + 1 + close_bracket + 2..idx + 1 + close_bracket + 2 + close_paren];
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

/// Escapes Markdown syntax in literal text so Obsidian and other CommonMark readers show it
/// verbatim. Intraword underscores (snake_case) are left alone.
pub fn escape_markdown_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &ch) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let escape = match ch {
            '\\' | '*' | '`' | '[' | ']' => true,
            '_' => {
                !(prev.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric))
            }
            '~' => next == Some('~') || prev == Some('~'),
            '=' => next == Some('=') || prev == Some('='),
            '<' => next.is_some_and(|c| c.is_ascii_alphabetic() || c == '/'),
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escapes characters that would turn the start of a paragraph into another block.
pub fn escape_line_start(line: String) -> String {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let needs_escape = trimmed.starts_with('#')
        || trimmed.starts_with('>')
        || trimmed.starts_with("- ")
        || trimmed.starts_with("+ ")
        || matches!(trimmed, "---" | "***" | "___" | "-" | "+")
        || parse_numbered_list_line(trimmed).is_some()
        || (trimmed.starts_with('|') && trimmed.len() > 1);
    if !needs_escape {
        return line;
    }
    let mut out = String::with_capacity(line.len() + 1);
    out.push_str(&line[..indent]);
    if let Some(body) = parse_numbered_list_line(trimmed) {
        let digits = trimmed.len() - body.len() - 2;
        out.push_str(&trimmed[..digits]);
        out.push('\\');
        out.push_str(&trimmed[digits..]);
    } else {
        out.push('\\');
        out.push_str(trimmed);
    }
    out
}

/// Serializes runs for external Markdown readers (Obsidian). Literal text is escaped and
/// `dendrite:<id>` links become `[[Title]]` wikilinks when `resolve_title` knows the note.
pub fn runs_to_portable_markdown(
    runs: &[TextRun],
    resolve_title: &dyn Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::new();
    for run in runs {
        let marks = &run.marks;
        if let Some(target) = marks
            .link
            .as_deref()
            .and_then(|url| url.strip_prefix("dendrite:"))
            && let Some(title) = resolve_title(target)
        {
            let label = run.text.trim();
            if label == title {
                out.push_str(&format!("[[{title}]]"));
            } else {
                out.push_str(&format!("[[{title}|{label}]]"));
            }
            continue;
        }
        let mut segment = if marks.code {
            let ticks = if run.text.contains('`') { "``" } else { "`" };
            format!("{ticks}{}{ticks}", run.text)
        } else {
            let mut segment = escape_markdown_text(&run.text);
            if marks.bold {
                segment = format!("**{segment}**");
            }
            if marks.italic {
                segment = format!("*{segment}*");
            }
            if marks.strikethrough {
                segment = format!("~~{segment}~~");
            }
            if marks.background.is_some() && !segment.trim().is_empty() {
                segment = format!("=={segment}==");
            }
            if marks.underline {
                segment = format!("<u>{segment}</u>");
            }
            segment
        };
        if !marks.code
            && let Some(url) = &marks.link
        {
            segment = format!("[{segment}]({url})");
        }
        out.push_str(&segment);
    }
    out
}

/// Turns literal `[[Title]]` / `[[Title|alias]]` in plain runs into link runs when `resolve`
/// knows the title (returns the link target, e.g. `dendrite:<id>`). Unknown titles stay as
/// typed. Returns `None` when nothing changed.
pub fn link_wikilinks(
    runs: &[TextRun],
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<TextRun>> {
    let mut out = Vec::with_capacity(runs.len());
    let mut changed = false;
    for run in runs {
        if run.marks.code || run.marks.link.is_some() || !run.text.contains("[[") {
            out.push(run.clone());
            continue;
        }
        let mut rest = run.text.as_str();
        while let Some(open) = rest.find("[[") {
            let Some(close_rel) = rest[open + 2..].find("]]") else {
                break;
            };
            let inner = &rest[open + 2..open + 2 + close_rel];
            let (title, label) = inner.split_once('|').unwrap_or((inner, inner));
            let target = (!title.trim().is_empty() && !inner.contains(['[', ']', '\n']))
                .then(|| resolve(title.trim()))
                .flatten();
            let Some(target) = target else {
                out.push(TextRun::styled(&rest[..open + 2], run.marks.clone()));
                rest = &rest[open + 2..];
                continue;
            };
            if open > 0 {
                out.push(TextRun::styled(&rest[..open], run.marks.clone()));
            }
            let mut marks = run.marks.clone();
            marks.link = Some(target);
            out.push(TextRun::styled(label.trim(), marks));
            rest = &rest[open + 4 + close_rel..];
            changed = true;
        }
        if !rest.is_empty() {
            out.push(TextRun::styled(rest, run.marks.clone()));
        }
    }
    changed.then(|| normalize_runs(out))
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
            if run.marks.background.is_some() && !segment.trim().is_empty() {
                segment = format!("=={segment}==");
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
    #[test]
    fn callouts_round_trip_through_obsidian_markdown() {
        let doc = BlockDocument::from_markdown("> [!tip] Use **this**\n> second line\nafter");
        assert_eq!(doc.blocks.len(), 2);
        match &doc.blocks[0].kind {
            BlockKind::Callout { callout, runs } => {
                assert_eq!(callout, "tip");
                assert_eq!(runs_plain_text(runs), "Use this\nsecond line");
            }
            other => panic!("expected callout, got {other:?}"),
        }
        let markdown = doc.to_markdown();
        assert!(markdown.starts_with("> [!tip] Use **this**\n> second line\n"));
        assert_eq!(
            BlockDocument::from_markdown(&markdown).blocks[0].kind,
            doc.blocks[0].kind
        );
        let portable = doc.to_portable_markdown(&|_| None);
        assert!(portable.starts_with("> [!tip]\n> Use **this**\n> second line\n\nafter"));
        // Obsidian's title-only form keeps the body from the following lines.
        let doc = BlockDocument::from_markdown(&portable);
        assert_eq!(doc.blocks[0].plain_text(), "Use this\nsecond line");
        // Enter on an empty callout leaves it, Backspace at its start turns it into text.
        let mut doc = BlockDocument {
            blocks: vec![Block::callout("note", "")],
            ..BlockDocument::empty()
        };
        let id = doc.blocks[0].id;
        doc.split_block(id, 0);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Paragraph { .. }));
    }
    #[test]
    fn inline_autoformat_closes_markers_like_notion() {
        let fmt = |text: &str| autoformat_inline(&[TextRun::plain(text)], text.len());
        let (runs, cursor) = fmt("say **hi**").unwrap();
        assert_eq!(runs_plain_text(&runs), "say hi");
        assert_eq!(cursor, 6);
        assert!(runs[1].marks.bold && !runs[0].marks.bold);
        assert!(fmt("say **hi*").is_none(), "closing ** still pending");
        assert!(fmt("*it*").unwrap().0[0].marks.italic);
        assert!(fmt("`x`").unwrap().0[0].marks.code);
        assert!(fmt("~~no~~").unwrap().0[0].marks.strikethrough);
        assert_eq!(
            fmt("==hl==").unwrap().0[0].marks.background,
            Some(TextColor::Amber)
        );
        assert!(fmt("snake_case_name_").is_none());
        assert!(fmt("2*3*").is_none());
        assert!(fmt("** x**").is_none());
        assert!(fmt("**").is_none());
        // Caret in the middle: only the text before the caret counts.
        let runs = [TextRun::plain("a **b** tail")];
        let (out, cursor) = autoformat_inline(&runs, 7).unwrap();
        assert_eq!(runs_plain_text(&out), "a b tail");
        assert_eq!(cursor, 3);
        // Typing right after the formatted span is plain again.
        let (bold, at) = fmt("**b**").unwrap();
        let typed = update_plain_text_with_boundary(&bold, "bc", Some(at));
        assert!(typed[0].marks.bold && !typed[1].marks.bold);
    }

    use super::*;

    #[test]
    fn spaced_asterisks_stay_literal_arithmetic() {
        let runs = parse_inline_markdown("food = 55 * nights * travelers");
        assert_eq!(runs_plain_text(&runs), "food = 55 * nights * travelers");
        assert!(runs.iter().all(|run| !run.marks.italic));
        let runs = parse_inline_markdown("a ** b ** c and *real* **bold**");
        assert_eq!(runs_plain_text(&runs), "a ** b ** c and real bold");
        assert!(
            runs.iter()
                .any(|run| run.marks.italic && run.text == "real")
        );
        assert!(runs.iter().any(|run| run.marks.bold && run.text == "bold"));
    }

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
        assert!(matches!(
            doc.blocks[0].kind,
            BlockKind::Heading { level: 1, .. }
        ));

        assert!(doc.move_blocks(&[ids[2]], 0));
        assert_eq!(doc.blocks[0].id, ids[2]);
        assert_eq!(doc.blocks[1].id, ids[0]);
        assert_eq!(doc.blocks[2].id, ids[1]);
    }

    #[test]
    fn duplicating_blocks_assigns_fresh_ids_and_moving_group_is_atomic() {
        let mut doc =
            BlockDocument::from_markdown("# Pizza\nServings: 4\nFlour: 500 g\nWater: 325 g");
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

    fn texts(doc: &BlockDocument) -> Vec<String> {
        doc.blocks.iter().map(Block::plain_text).collect()
    }

    #[test]
    fn enter_at_start_of_heading_or_checked_todo_inserts_empty_block_above() {
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![Block::heading(2, "Plan"), Block::checklist(true, "Done", 1)],
        };
        let heading = doc.blocks[0].id;
        assert_eq!(doc.split_block(heading, 0), Some(heading));
        assert!(matches!(doc.blocks[0].kind, BlockKind::Paragraph { .. }));
        assert_eq!(doc.blocks[1].id, heading);
        assert!(matches!(
            doc.blocks[1].kind,
            BlockKind::Heading { level: 2, .. }
        ));
        assert_eq!(texts(&doc), vec!["", "Plan", "Done"]);

        let todo = doc.blocks[2].id;
        assert_eq!(doc.split_block(todo, 0), Some(todo));
        assert!(matches!(
            doc.blocks[2].kind,
            BlockKind::Checklist {
                checked: false,
                indent: 1,
                ..
            }
        ));
        assert!(matches!(
            doc.blocks[3].kind,
            BlockKind::Checklist { checked: true, .. }
        ));
        assert_eq!(doc.blocks[3].plain_text(), "Done");
    }

    #[test]
    fn enter_on_empty_nested_list_item_outdents_before_exiting_the_list() {
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![Block::bulleted("a", 0), Block::bulleted("", 2)],
        };
        let id = doc.blocks[1].id;
        doc.split_block(id, 0);
        assert_eq!(doc.blocks[1].indent(), 1);
        doc.split_block(id, 0);
        assert_eq!(doc.blocks[1].indent(), 0);
        assert!(matches!(doc.blocks[1].kind, BlockKind::BulletedList { .. }));
        doc.split_block(id, 0);
        assert!(matches!(doc.blocks[1].kind, BlockKind::Paragraph { .. }));
    }

    #[test]
    fn backspace_in_empty_paragraph_after_code_or_table_moves_to_previous_block() {
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::code("js", "1 + 1"),
                Block::paragraph(""),
                Block::table(vec!["A".into()], vec![]),
                Block::paragraph("keep"),
            ],
        };
        let code = doc.blocks[0].id;
        let empty = doc.blocks[1].id;
        assert_eq!(doc.merge_with_previous(empty), Some((code, 5)));
        assert_eq!(doc.blocks.len(), 3);
        let keep = doc.blocks[2].id;
        assert_eq!(doc.merge_with_previous(keep), None);
        assert_eq!(doc.blocks.len(), 3);
    }

    #[test]
    fn forward_delete_joins_the_next_text_block_and_drops_dividers() {
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::paragraph("one"),
                Block::divider(),
                Block::bulleted("two", 0),
                Block::code("", "x"),
            ],
        };
        let first = doc.blocks[0].id;
        assert_eq!(doc.merge_with_next(first), Some((first, 3)));
        assert_eq!(doc.blocks.len(), 3);
        assert_eq!(doc.merge_with_next(first), Some((first, 3)));
        assert_eq!(texts(&doc), vec!["onetwo", "x"]);
        assert_eq!(doc.merge_with_next(first), None);
    }

    #[test]
    fn indent_is_capped_one_level_below_the_previous_list_item() {
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::paragraph("intro"),
                Block::bulleted("a", 0),
                Block::bulleted("b", 0),
            ],
        };
        let a = doc.blocks[1].id;
        let b = doc.blocks[2].id;
        assert!(
            !doc.indent_blocks(&[a], 1),
            "no parent above the first item"
        );
        assert!(doc.indent_blocks(&[b], 1));
        assert!(!doc.indent_blocks(&[b], 1), "cannot skip a level");
        assert_eq!(doc.blocks[2].indent(), 1);
        assert!(doc.indent_blocks(&[b], -1));
        assert_eq!(doc.blocks[2].indent(), 0);
    }

    #[test]
    fn numbering_continues_across_nested_bullets_and_restarts_after_paragraphs() {
        let doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::numbered("one", 0),
                Block::bulleted("child", 1),
                Block::numbered("two", 0),
                Block::numbered("two.a", 1),
                Block::numbered("three", 0),
                Block::paragraph("break"),
                Block::numbered("again", 0),
            ],
        };
        assert_eq!(
            doc.list_numbers(),
            vec![Some(1), None, Some(2), Some(1), Some(3), None, Some(1)]
        );
        assert!(doc.to_markdown().contains("\n3. three"));
    }

    #[test]
    fn portable_markdown_separates_containers_escapes_text_and_uses_wikilinks() {
        let mut link = TextMarks::default();
        link.link = Some("dendrite:abc".into());
        let mut highlight = TextMarks::default();
        highlight.background = Some(TextColor::Amber);
        let doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::heading(1, "Trip"),
                Block::quote("Pack light"),
                Block::paragraph("after quote"),
                Block::bulleted("item", 0),
                Block::paragraph("2 * 3 = 6 and my_var"),
                Block::table(vec!["A".into()], vec![vec!["x|y".into()]]),
                Block::paragraph("# not a heading"),
                Block {
                    id: BlockId::new(),
                    kind: BlockKind::Paragraph {
                        runs: vec![
                            TextRun::plain("See "),
                            TextRun::styled("Rome", link),
                            TextRun::plain(" "),
                            TextRun::styled("now", highlight),
                        ],
                    },
                    color: None,
                },
                Block::view(ViewSpecId::from_u128(1), true),
            ],
        };
        let md = doc.to_portable_markdown(&|id| (id == "abc").then(|| "Rome".to_owned()));
        assert_eq!(
            md,
            "# Trip\n\n> Pack light\n\nafter quote\n\n- item\n\n2 \\* 3 = 6 and my_var\n\n| A |\n| --- |\n| x\\|y |\n\n\\# not a heading\nSee [[Rome]] ==now==\n"
        );
        // Escapes and highlights parse back to the same runs.
        let reparsed = parse_inline_markdown("2 \\* 3 ==now== a == b");
        assert_eq!(runs_plain_text(&reparsed), "2 * 3 now a == b");
        assert!(
            reparsed
                .iter()
                .any(|r| r.text == "now" && r.marks.background.is_some())
        );
    }

    #[test]
    fn image_blocks_round_trip_through_markdown_with_width_and_escaped_alt() {
        let hash = "a".repeat(64);
        let mut doc = BlockDocument {
            version: BLOCK_DOCUMENT_VERSION,
            blocks: vec![
                Block::paragraph("ECG"),
                Block::image(hash.clone(), "png", "V1 [onda] \\ T"),
                Block::paragraph("after"),
            ],
        };
        let id = doc.blocks[1].id;
        assert!(doc.set_image_width(id, Some(250)));
        assert!(
            !doc.set_image_width(id, Some(100)),
            "clamped to the same width"
        );
        let md = doc.to_markdown();
        assert!(md.contains(&format!(
            "![V1 \\[onda\\] \\\\ T](dendrite-asset:{hash}.png#w=100)"
        )));
        let reparsed = BlockDocument::from_markdown(&md);
        assert_eq!(reparsed.blocks.len(), 3);
        assert_eq!(
            reparsed.blocks[1].kind,
            BlockKind::Image {
                asset: hash.clone(),
                format: "png".into(),
                alt: "V1 [onda] \\ T".into(),
                width_pct: Some(100),
            }
        );
        assert_eq!(doc.image_assets(), vec![hash.clone()]);
        // Evaluation never sees the image line; portable export points at `assets/`.
        assert!(!doc.to_eval_markdown_with_map().markdown.contains("!["));
        let portable = doc.to_portable_markdown(&|_| None);
        assert!(portable.contains(&format!("](assets/{hash}.png)")));
    }

    #[test]
    fn image_line_parsing_rejects_foreign_urls_and_bad_hashes() {
        for line in [
            "![x](https://example.com/a.png)",
            "![x](dendrite-asset:abc.png)",
            "![x](dendrite-asset:{h}.png#w=big)",
        ] {
            let line = line.replace("{h}", &"b".repeat(64));
            let doc = BlockDocument::from_markdown(&line);
            assert!(
                !matches!(doc.blocks[0].kind, BlockKind::Image { .. }),
                "{line} must not become an image"
            );
        }
        let ok = format!("![](dendrite-asset:{}.jpg#w=5)", "c".repeat(64));
        let doc = BlockDocument::from_markdown(&ok);
        assert!(matches!(
            doc.blocks[0].kind,
            BlockKind::Image {
                width_pct: Some(MIN_IMAGE_WIDTH_PCT),
                ..
            }
        ));
    }

    #[test]
    fn undo_skips_snapshots_of_edits_that_changed_nothing() {
        let mut history = DocumentHistory::default();
        let mut doc = BlockDocument::from_markdown("a");
        history.push_before_edit(doc.clone());
        doc.blocks[0].set_plain_text("ab");
        let edited = doc.clone();
        // A move at the document edge changed nothing but still pushed a snapshot.
        history.push_before_edit(doc.clone());
        let undone = history.undo(edited.clone()).unwrap();
        assert_eq!(undone.blocks[0].plain_text(), "a");
        assert_eq!(history.redo(undone).unwrap(), edited);
        assert!(history.redo(edited).is_none());
    }

    #[test]
    fn wikilinks_become_links_only_for_known_titles() {
        let resolve = |title: &str| (title == "Rome").then(|| "dendrite:1".to_owned());
        let runs = vec![TextRun::plain(
            "Go to [[Rome|the city]] and [[Paris]] or [[Rome]].",
        )];
        let linked = link_wikilinks(&runs, &resolve).unwrap();
        assert_eq!(
            runs_plain_text(&linked),
            "Go to the city and [[Paris]] or Rome."
        );
        let links: Vec<_> = linked.iter().filter(|r| r.marks.link.is_some()).collect();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].text, "the city");
        assert!(link_wikilinks(&[TextRun::plain("[[Paris]]")], &resolve).is_none());
        let mut code = TextMarks::default();
        code.code = true;
        assert!(link_wikilinks(&[TextRun::styled("[[Rome]]", code)], &resolve).is_none());
    }

    #[test]
    fn typing_after_a_link_does_not_extend_it_but_typing_inside_does() {
        let mut link = TextMarks::default();
        link.link = Some("dendrite:1".into());
        let runs = vec![
            TextRun::plain("see "),
            TextRun::styled("Rome", link.clone()),
        ];
        let after = update_plain_text_preserving_marks(&runs, "see Rome now");
        assert_eq!(after.last().unwrap().text, " now");
        assert!(after.last().unwrap().marks.link.is_none());
        let inside = update_plain_text_preserving_marks(&runs, "see Roome");
        assert_eq!(inside.last().unwrap().text, "Roome");
        assert_eq!(inside.last().unwrap().marks.link, link.link);
    }
}
