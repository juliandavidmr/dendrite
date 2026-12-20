use std::{
    cell::{Cell, RefCell},
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, Bounds, Context, Corner, EntityInputHandler, Focusable, FontStyle, FontWeight,
    HighlightStyle, KeyDownEvent, MouseButton, Pixels, Point, SharedString, StyledText,
    UnderlineStyle, Window, anchored, deferred, div, list, point, prelude::*, px,
};
use gpui_component::{
    RopeExt as _, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{
        Backspace, Delete, Enter, Escape, IndentInline, Input, InputState, MoveDown, MoveLeft,
        MoveRight, MoveUp, OutdentInline, Paste, Redo, SelectAll, SelectToEnd, SelectToStart, Undo,
    },
    tooltip::Tooltip,
};
use notes_domain::{
    Block, BlockConversion, BlockDocument, BlockId, BlockKind, DocumentHistory, MarkAction,
    TextColor, TextRun, ViewSpecId, normalize_runs, runs_plain_text, split_runs_at,
};
use notes_i18n::{t, tn};
use notes_runner::ExecutionTrigger;

use crate::app_state::AnnotationRow;

use super::{EDITOR_PAD_X, Editor, InputEntity, icons, inline, theme};

#[derive(Clone, Debug)]
pub(super) struct DragBlocks {
    pub ids: Vec<BlockId>,
    pub label: SharedString,
}

/// A left-button drag that started on a block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PointerDrag {
    /// Block the press started on.
    pub origin: BlockId,
    /// The drag left `origin`: it now selects whole blocks instead of text.
    pub blocks: bool,
    /// Text selection dragged on `origin` while it is not being edited: (anchor, head) byte
    /// offsets. Painted on the static text and handed to the input on release.
    pub text: Option<(usize, usize)>,
}

impl PointerDrag {
    /// Non-empty text range being drag-selected on `block`.
    pub(super) fn text_selection(&self, block: BlockId) -> Option<Range<usize>> {
        let (anchor, head) = self.text.filter(|_| self.origin == block && !self.blocks)?;
        (anchor != head).then(|| anchor.min(head)..anchor.max(head))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SlashCommand {
    pub id: &'static str,
    pub action: SlashAction,
}

impl SlashCommand {
    /// Name shown in the menu, in the current language.
    pub(super) fn label(&self) -> String {
        match self.id {
            "text" => t!("editor.text"),
            "h1" => t!("editor.heading_1"),
            "h2" => t!("editor.heading_2"),
            "h3" => t!("editor.heading_3"),
            "bullet" => t!("editor.bulleted_list"),
            "numbered" => t!("editor.numbered_list"),
            "todo" => t!("editor.to_do_list"),
            "quote" => t!("editor.quote"),
            "callout" => t!("editor.callout"),
            "code" => t!("editor.code_block"),
            "table" => t!("editor.table"),
            "divider" => t!("editor.divider"),
            "image" => t!("editor.image"),
            "view" => t!("editor.live_view"),
            _ => String::new(),
        }
    }

    /// One-line description shown under the name, in the current language.
    pub(super) fn hint(&self) -> String {
        match self.id {
            "text" => t!("editor.hint.text"),
            "h1" => t!("editor.hint.heading_1"),
            "h2" => t!("editor.hint.heading_2"),
            "h3" => t!("editor.hint.heading_3"),
            "bullet" => t!("editor.hint.bulleted_list"),
            "numbered" => t!("editor.hint.numbered_list"),
            "todo" => t!("editor.hint.to_do_list"),
            "quote" => t!("editor.hint.quote"),
            "callout" => t!("editor.hint.callout"),
            "code" => t!("editor.hint.code"),
            "table" => t!("editor.hint.table"),
            "divider" => t!("editor.hint.divider"),
            "image" => t!("editor.hint.image"),
            "view" => t!("editor.hint.live_view"),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SlashAction {
    Convert(BlockConversion),
    InsertTable,
    InsertDivider,
    InsertImage,
    AskLiveView,
}

pub(super) const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        id: "text",
        action: SlashAction::Convert(BlockConversion::Paragraph),
    },
    SlashCommand {
        id: "h1",
        action: SlashAction::Convert(BlockConversion::Heading(1)),
    },
    SlashCommand {
        id: "h2",
        action: SlashAction::Convert(BlockConversion::Heading(2)),
    },
    SlashCommand {
        id: "h3",
        action: SlashAction::Convert(BlockConversion::Heading(3)),
    },
    SlashCommand {
        id: "bullet",
        action: SlashAction::Convert(BlockConversion::BulletedList),
    },
    SlashCommand {
        id: "numbered",
        action: SlashAction::Convert(BlockConversion::NumberedList),
    },
    SlashCommand {
        id: "todo",
        action: SlashAction::Convert(BlockConversion::Checklist),
    },
    SlashCommand {
        id: "quote",
        action: SlashAction::Convert(BlockConversion::Quote),
    },
    SlashCommand {
        id: "callout",
        action: SlashAction::Convert(BlockConversion::Callout),
    },
    SlashCommand {
        id: "code",
        action: SlashAction::Convert(BlockConversion::Code),
    },
    SlashCommand {
        id: "table",
        action: SlashAction::InsertTable,
    },
    SlashCommand {
        id: "divider",
        action: SlashAction::InsertDivider,
    },
    SlashCommand {
        id: "image",
        action: SlashAction::InsertImage,
    },
    SlashCommand {
        id: "view",
        action: SlashAction::AskLiveView,
    },
];

#[derive(Clone, Debug)]
pub(super) struct SlashMenuState {
    pub block_id: BlockId,
    pub query: String,
    pub selected: usize,
    /// Byte offset of the `/` that opened the menu.
    pub start: usize,
}

/// Extra words each slash command answers to (Notion/Obsidian vocabulary and Markdown).
fn slash_aliases(id: &str) -> &'static [&'static str] {
    match id {
        "text" => &["paragraph", "plain"],
        "h1" => &["title", "heading1", "#"],
        "h2" => &["subtitle", "heading2", "##"],
        "h3" => &["heading3", "###"],
        "bullet" => &["ul", "unordered", "list", "-"],
        "numbered" => &["ol", "ordered", "1."],
        "todo" => &["checkbox", "task", "check", "[]"],
        "quote" => &["blockquote", ">"],
        "callout" => &["note", "info", "tip", "warning", "admonition", "[!"],
        "code" => &["snippet", "```"],
        "table" => &["grid", "spreadsheet"],
        "divider" => &["hr", "line", "separator", "---"],
        "image" => &["picture", "photo", "img", "imagen", "figure", "upload"],
        "view" => &["ai", "query", "dashboard"],
        _ => &[],
    }
}

impl SlashMenuState {
    /// Commands matching the query, best first: label/id prefix, then word or alias prefix,
    /// then substring, then hint matches.
    pub fn filtered(&self) -> Vec<SlashCommand> {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return SLASH_COMMANDS.to_vec();
        }
        let mut scored: Vec<(u8, SlashCommand)> = SLASH_COMMANDS
            .iter()
            .copied()
            .filter_map(|cmd| {
                // Matches the translated name and description, so it works in the UI language.
                let label = cmd.label().to_lowercase();
                let score = if label.starts_with(&q) || cmd.id.starts_with(&q) {
                    0
                } else if label.split_whitespace().any(|word| word.starts_with(&q))
                    || slash_aliases(cmd.id)
                        .iter()
                        .any(|alias| alias.starts_with(&q))
                {
                    1
                } else if label.contains(&q) || cmd.id.contains(&q) {
                    2
                } else if cmd.hint().to_lowercase().contains(&q) {
                    3
                } else {
                    return None;
                };
                Some((score, cmd))
            })
            .collect();
        scored.sort_by_key(|(score, _)| *score);
        scored.into_iter().map(|(_, cmd)| cmd).collect()
    }
}

/// The `/query` being typed before `cursor`: a `/` at the start of the block or after a space,
/// followed by a short query on the same line. Returns the slash offset and the query.
pub(super) fn slash_query(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let head = text.get(..cursor)?;
    let start = head.rfind('/')?;
    if head[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    let query = &head[start + 1..];
    (!query.contains('\n') && !query.starts_with(' ') && !query.contains("  ") && query.len() <= 24)
        .then_some((start, query))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TableCellTarget {
    pub block_id: BlockId,
    /// `None` edits a header cell; `Some(row_idx)` edits a body row cell.
    pub row: Option<usize>,
    pub col: usize,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BlockMenuState {
    pub block_id: BlockId,
    pub anchor: Point<Pixels>,
    pub submenu: Option<BlockSubmenu>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BlockSubmenu {
    TurnInto,
    Color,
}

const TURN_INTO_OPTIONS: [BlockConversion; 10] = [
    BlockConversion::Paragraph,
    BlockConversion::Heading(1),
    BlockConversion::Heading(2),
    BlockConversion::Heading(3),
    BlockConversion::BulletedList,
    BlockConversion::NumberedList,
    BlockConversion::Checklist,
    BlockConversion::Quote,
    BlockConversion::Callout,
    BlockConversion::Code,
];

/// "Turn into" menu label of a block type, in the current language.
fn turn_into_label(conversion: BlockConversion) -> String {
    match conversion {
        BlockConversion::Paragraph => t!("editor.text"),
        BlockConversion::Heading(1) => t!("editor.heading_1"),
        BlockConversion::Heading(2) => t!("editor.heading_2"),
        BlockConversion::Heading(_) => t!("editor.heading_3"),
        BlockConversion::BulletedList => t!("editor.bulleted_list"),
        BlockConversion::NumberedList => t!("editor.numbered_list"),
        BlockConversion::Checklist => t!("editor.to_do"),
        BlockConversion::Quote => t!("editor.quote"),
        BlockConversion::Callout => t!("editor.callout"),
        BlockConversion::Code => t!("editor.code"),
    }
}

/// Name of a text color in the block Color menu, in the current language.
fn color_label(color: TextColor) -> String {
    match color {
        TextColor::Default => t!("editor.color_default"),
        TextColor::Gray => t!("editor.color_gray"),
        TextColor::Red => t!("editor.color_red"),
        TextColor::Orange => t!("editor.color_orange"),
        TextColor::Amber => t!("editor.color_amber"),
        TextColor::Green => t!("editor.color_green"),
        TextColor::Blue => t!("editor.color_blue"),
        TextColor::Purple => t!("editor.color_purple"),
    }
}

/// Notion-style bullets: •, ◦, ▪ repeating by nesting depth.
pub(super) fn bullet_for_depth(indent: u8) -> &'static str {
    ["•", "◦", "▪"][indent as usize % 3]
}

/// Numbered-list marker by depth: 1. → a. → i. (Notion). Markdown export keeps digits.
pub(super) fn list_marker(number: usize, indent: u8) -> String {
    match indent % 3 {
        1 => {
            let mut n = number.max(1);
            let mut letters = Vec::new();
            while n > 0 {
                n -= 1;
                letters.push((b'a' + (n % 26) as u8) as char);
                n /= 26;
            }
            format!("{}.", letters.into_iter().rev().collect::<String>())
        }
        2 => format!("{}.", roman(number.max(1))),
        _ => format!("{number}."),
    }
}

fn roman(mut n: usize) -> String {
    const TABLE: [(usize, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, numeral) in TABLE {
        while n >= value {
            out.push_str(numeral);
            n -= value;
        }
    }
    out
}

/// Placeholder of the focused, empty block (Notion). Stored as a key, not text, so it is
/// translated when shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Placeholder {
    Heading1,
    Heading2,
    Heading3,
    List,
    Todo,
    EmptyQuote,
    Callout,
    Empty,
    Default,
}

impl Placeholder {
    /// The placeholder text in the current language.
    pub(super) fn text(self) -> String {
        match self {
            Placeholder::Heading1 => t!("editor.heading_1"),
            Placeholder::Heading2 => t!("editor.heading_2"),
            Placeholder::Heading3 => t!("editor.heading_3"),
            Placeholder::List => t!("editor.placeholder.list"),
            Placeholder::Todo => t!("editor.to_do"),
            Placeholder::EmptyQuote => t!("editor.placeholder.empty_quote"),
            Placeholder::Callout => t!("editor.callout"),
            Placeholder::Empty => String::new(),
            Placeholder::Default => t!("editor.placeholder.default"),
        }
    }
}

pub(super) fn placeholder_for(kind: &BlockKind) -> Placeholder {
    match kind {
        BlockKind::Heading { level: 1, .. } => Placeholder::Heading1,
        BlockKind::Heading { level: 2, .. } => Placeholder::Heading2,
        BlockKind::Heading { .. } => Placeholder::Heading3,
        BlockKind::BulletedList { .. } | BlockKind::NumberedList { .. } => Placeholder::List,
        BlockKind::Checklist { .. } => Placeholder::Todo,
        BlockKind::Quote { .. } => Placeholder::EmptyQuote,
        BlockKind::Callout { .. } => Placeholder::Callout,
        BlockKind::Code { .. } => Placeholder::Empty,
        _ => Placeholder::Default,
    }
}

/// Glyph shown before a callout, by Obsidian callout type.
pub(super) fn callout_icon(callout: &str) -> &'static str {
    match callout {
        "tip" | "hint" | "important" => "💡",
        "warning" | "caution" | "attention" => "⚠️",
        "danger" | "error" | "bug" | "failure" | "fail" | "missing" => "⛔",
        "success" | "check" | "done" => "✅",
        "question" | "help" | "faq" => "❓",
        "todo" => "☑️",
        "example" => "📋",
        "quote" | "cite" => "❝",
        "abstract" | "summary" | "tldr" => "📝",
        _ => "ℹ️",
    }
}

/// Notion's Cmd+Option+digit "turn into" shortcuts.
pub(super) fn turn_into_shortcut(key: &str) -> Option<BlockConversion> {
    Some(match key {
        "0" => BlockConversion::Paragraph,
        "1" => BlockConversion::Heading(1),
        "2" => BlockConversion::Heading(2),
        "3" => BlockConversion::Heading(3),
        "4" => BlockConversion::Checklist,
        "5" => BlockConversion::BulletedList,
        "6" => BlockConversion::NumberedList,
        "8" => BlockConversion::Code,
        _ => return None,
    })
}

fn block_conversion_of(kind: &BlockKind) -> Option<BlockConversion> {
    Some(match kind {
        BlockKind::Paragraph { .. } => BlockConversion::Paragraph,
        BlockKind::Heading { level, .. } => BlockConversion::Heading(*level),
        BlockKind::BulletedList { .. } => BlockConversion::BulletedList,
        BlockKind::NumberedList { .. } => BlockConversion::NumberedList,
        BlockKind::Checklist { .. } => BlockConversion::Checklist,
        BlockKind::Quote { .. } => BlockConversion::Quote,
        BlockKind::Callout { .. } => BlockConversion::Callout,
        BlockKind::Code { .. } => BlockConversion::Code,
        _ => return None,
    })
}

/// One row of the block action menu: optional icon, label, trailing hint.
fn menu_row(
    id: impl Into<gpui::ElementId>,
    icon: Option<&'static str>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    danger: bool,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let ink = if danger {
        theme::danger()
    } else {
        theme::ink()
    };
    div()
        .id(id)
        .h(px(28.))
        .px_2()
        .gap_2()
        .flex()
        .items_center()
        .rounded(px(theme::RADIUS_MD))
        .cursor_pointer()
        .text_sm()
        .text_color(ink)
        .when(active, |d| d.bg(theme::sidebar_hover()))
        .hover(|s| {
            if danger {
                s.bg(theme::tint_danger())
            } else {
                s.bg(theme::sidebar_hover())
            }
        })
        .active(|s| s.bg(theme::sidebar_active()))
        .child(
            div()
                .w(px(16.))
                .flex()
                .justify_center()
                .when_some(icon, |d, icon| {
                    d.child(icons::icon_sized(
                        icon,
                        14.,
                        if danger {
                            theme::danger()
                        } else {
                            theme::ink_muted()
                        },
                    ))
                }),
        )
        .child(div().flex_1().child(label.into()))
        .when_some(trailing, |d, t| d.child(t))
}

fn menu_hint(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_xs()
        .text_color(theme::ink_subtle())
        .child(text.into())
        .into_any_element()
}

fn menu_separator() -> AnyElement {
    div()
        .h(px(1.))
        .mx_1()
        .my_1()
        .bg(theme::border_subtle())
        .into_any_element()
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
    pub block_menu: Option<BlockMenuState>,
    pub syncing_input: bool,
    typing: Option<(BlockId, Instant)>,
    /// A mouse button is held inside the editor (e.g. drag-selecting text).
    pub pointer_down: bool,
    /// Left-button press that started on a block row, tracked to turn a drag that leaves the
    /// block into a block selection (Notion).
    pub pointer_drag: Option<PointerDrag>,
    /// Text selection the format bar is waiting on, and since when it is stable.
    format_bar_pending: RefCell<Option<(BlockId, Range<usize>, Instant)>>,
    format_bar_wake: Cell<bool>,
    /// Text layouts of unfocused blocks from the last frame: (byte offset of the line,
    /// layout, is placeholder). Used to place the caret where the user clicks.
    pub text_layouts: RefCell<std::collections::HashMap<BlockId, Vec<LineLayout>>>,
    /// Moving end of a Shift+Arrow block selection (the anchor stays fixed).
    pub selection_head: Option<BlockId>,
    /// Focus target while blocks are selected (Esc), so keys don't type into a block.
    pub selection_focus: gpui::FocusHandle,
    /// Offset where the next typed text is plain (right after an inline autoformat).
    pub plain_boundary: Option<(BlockId, usize)>,
    /// Column kept while moving the caret through blocks with ↑/↓: (block, caret, x).
    pub vertical_goal: Option<(BlockId, usize, Pixels)>,
    /// `/` whose menu was closed with Esc; typing after it doesn't reopen the menu.
    pub slash_dismissed: Option<(BlockId, usize)>,
    pub slash_scroll: gpui::ScrollHandle,
    /// Window origin of the focused block's text, for popovers anchored at the caret.
    pub active_input_origin: std::rc::Rc<Cell<Point<Pixels>>>,
    /// Width of the focused block's text from the last frame, to tell whether a result pill
    /// still fits after the last character.
    pub active_input_width: std::rc::Rc<Cell<Pixels>>,
    /// Frames left to re-render after that width changed: the input re-wraps a frame or two
    /// later, and pills placed from its old layout would sit mid-text until then.
    pub active_input_settle: std::rc::Rc<Cell<u8>>,
    /// Width of each unfocused annotated block from the last frame (same purpose).
    pub annotated_widths: std::rc::Rc<RefCell<std::collections::HashMap<BlockId, Pixels>>>,
    /// Rendered width of each block's context pills last frame, to place them after text.
    pub context_pill_widths: std::rc::Rc<RefCell<std::collections::HashMap<BlockId, Pixels>>>,
    /// Placeholder currently set on the shared input, with the language it was translated to
    /// (it depends on the block type).
    pub input_placeholder: Option<(Placeholder, notes_i18n::Language)>,
    /// Decoded image handles by asset hash (`None` = missing or unreadable asset).
    pub images: std::collections::HashMap<String, Option<super::image_block::LoadedImage>>,
    /// Image being resized and its live width percentage, committed on mouse up.
    pub image_resize: Option<(BlockId, u8)>,
    /// Virtualized block rows plus one trailing item (add-block button and backlinks): only
    /// rows near the viewport are built, laid out and painted each frame.
    pub list: gpui::ListState,
    /// Block ids the list state was last spliced for, to keep cached row heights and the
    /// scroll position across edits.
    list_ids: Vec<BlockId>,
    /// Block whose row the list keeps rendered while it is scrolled out of view, so the
    /// focused input keeps receiving keys.
    list_focus: Option<BlockId>,
    /// Per-row inputs computed once per frame, read by the list's row renderer.
    row_plans: Vec<RowPlan>,
}

/// What a block row needs besides the block itself, computed in one pass over the document.
#[derive(Clone, Default)]
pub(super) struct RowPlan {
    list_number: usize,
    code_entry: Option<(usize, notes_runner::CodeBlock)>,
    compact: bool,
    annotations: Vec<BlockAnnotation>,
}

/// Rows rendered beyond the viewport so scrolling doesn't pop in blank space.
const LIST_OVERDRAW: f32 = 800.0;

const SLASH_MENU_MAX_HEIGHT: f32 = 320.0;

/// A painted line of an unfocused block: (byte offset of the line, layout, is placeholder).
pub(super) type LineLayout = (usize, gpui::TextLayout, bool);

/// How long a text selection must stay unchanged before the format bar appears.
const FORMAT_BAR_DELAY: Duration = Duration::from_millis(400);

impl BlockEditorState {
    pub fn new(window: &mut Window, cx: &mut Context<Editor>) -> Self {
        let active_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .auto_grow(1, 24)
                .placeholder(t!("editor.placeholder.input"))
        });
        let table_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t!("editor.placeholder.cell_value")));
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
            pointer_down: false,
            pointer_drag: None,
            format_bar_pending: RefCell::new(None),
            format_bar_wake: Cell::new(false),
            text_layouts: RefCell::new(std::collections::HashMap::new()),
            selection_head: None,
            selection_focus: cx.focus_handle(),
            plain_boundary: None,
            vertical_goal: None,
            slash_dismissed: None,
            slash_scroll: gpui::ScrollHandle::new(),
            active_input_origin: std::rc::Rc::new(Cell::new(Point::default())),
            active_input_width: std::rc::Rc::new(Cell::new(px(0.))),
            active_input_settle: std::rc::Rc::default(),
            annotated_widths: std::rc::Rc::default(),
            context_pill_widths: std::rc::Rc::default(),
            input_placeholder: None,
            images: std::collections::HashMap::new(),
            image_resize: None,
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(LIST_OVERDRAW)),
            list_ids: Vec::new(),
            list_focus: None,
            row_plans: Vec::new(),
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
        self.list.reset(0);
        self.list_ids.clear();
        self.list_focus = None;
        self.row_plans.clear();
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

/// Width assumed for a block's context pills before their first layout.
const CONTEXT_PILLS_DEFAULT_WIDTH: f32 = 90.0;

/// The annotation slot that renders `block_id`'s context pills on source line `line`.
fn context_slot(line: usize, block_id: BlockId) -> AnnotationRow {
    AnnotationRow {
        line,
        anchor_byte: 0,
        kind: notes_domain::InlineCalcKind::Notice,
        expression: String::new(),
        display: String::new(),
        is_error: false,
        ends_with_equals: false,
        is_ai: false,
        is_section_total: false,
        is_loading: false,
        context_block: Some(block_id),
    }
}

/// Row inputs for every block in one pass: list numbers, executable code entries, compact
/// list spacing and the calculation pills of each block's lines. Replaces per-row scans of
/// all spans and all annotations (quadratic in the note's length).
fn plan_rows(
    doc: &BlockDocument,
    projection: &notes_domain::MarkdownProjection,
    annotations: &[AnnotationRow],
    rendered_code_blocks: &[notes_runner::CodeBlock],
    code_blocks: &[notes_runner::CodeBlock],
) -> Vec<RowPlan> {
    let spans: std::collections::HashMap<BlockId, &notes_domain::BlockLineSpan> = projection
        .spans
        .iter()
        .map(|span| (span.block_id, span))
        .collect();
    // Spans are in document order and don't overlap, so each annotation's line maps to at
    // most one span by binary search on the span starts.
    let mut ordered: Vec<&notes_domain::BlockLineSpan> = projection.spans.iter().collect();
    ordered.sort_by_key(|span| span.lines.start);
    let mut by_block: std::collections::HashMap<BlockId, Vec<BlockAnnotation>> =
        std::collections::HashMap::new();
    for row in annotations {
        let at = ordered.partition_point(|span| span.lines.start <= row.line);
        if let Some(span) = at.checked_sub(1).map(|i| ordered[i])
            && span.lines.contains(&row.line)
        {
            by_block
                .entry(span.block_id)
                .or_default()
                .push((row.line - span.lines.start, row.clone()));
        }
    }

    let mut numbered_counters: Vec<usize> = vec![0; 8];
    let mut plans = Vec::with_capacity(doc.blocks.len());
    for (index, block) in doc.blocks.iter().enumerate() {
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
        let span = spans.get(&block.id).copied();
        let code_entry = if matches!(block.kind, BlockKind::Code { .. }) {
            span.and_then(|span| executable_for_block(rendered_code_blocks, code_blocks, span))
        } else {
            None
        };
        let compact = is_list_block(block) && index > 0 && is_list_block(&doc.blocks[index - 1]);
        plans.push(RowPlan {
            list_number,
            code_entry,
            compact,
            annotations: span
                .and_then(|_| by_block.remove(&block.id))
                .unwrap_or_default(),
        });
    }
    plans
}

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
    let mut pasted = BlockDocument::from_markdown(markdown.trim_end_matches('\n')).blocks;
    if pasted
        .iter()
        .all(|block| matches!(block.kind, BlockKind::Paragraph { .. }))
    {
        return paste_paragraphs(doc, index, selection, &pasted, history);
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

/// Plain-paragraph paste: one line stays inline (keeping `**marks**`), several lines become
/// one block each, the first joined to the text before the caret and the last to the text
/// after it (Notion). Returns `None` for unformatted single-line text so the input handles it.
fn paste_paragraphs(
    doc: &mut BlockDocument,
    index: usize,
    selection: Range<usize>,
    pasted: &[Block],
    history: &mut DocumentHistory,
) -> Option<(BlockId, usize)> {
    let source = &doc.blocks[index];
    let runs = source.runs()?;
    let lines: Vec<Vec<TextRun>> = pasted
        .iter()
        .map(|block| block.runs().map(<[TextRun]>::to_vec).unwrap_or_default())
        .collect();
    if lines.len() <= 1
        && lines
            .first()
            .is_none_or(|line| line.iter().all(|run| run.marks.is_plain()))
    {
        return None;
    }
    let (prefix, _) = split_runs_at(runs, selection.start);
    let (_, suffix) = split_runs_at(runs, selection.end);
    let mut blocks = Vec::with_capacity(lines.len());
    let last = lines.len() - 1;
    let mut focus = (source.id, 0);
    for (i, line) in lines.into_iter().enumerate() {
        let mut block = if i == 0 {
            source.clone()
        } else {
            // Later lines continue the list/quote kind, like Enter would.
            let mut next = source.clone();
            next.id = BlockId::new();
            if matches!(next.kind, BlockKind::Heading { .. }) {
                next = Block::paragraph("");
            }
            if let BlockKind::Checklist { checked, .. } = &mut next.kind {
                *checked = false;
            }
            next
        };
        let mut content = if i == 0 { prefix.clone() } else { Vec::new() };
        content.extend(line);
        let caret = runs_plain_text(&content).len();
        if i == last {
            content.extend(suffix.clone());
            focus = (block.id, caret);
        }
        *block.runs_mut()? = normalize_runs(content);
        blocks.push(block);
    }
    history.push_before_edit(doc.clone());
    doc.blocks.splice(index..=index, blocks);
    Some(focus)
}

fn styled_text_for_runs(
    runs: &[TextRun],
    block_color: Option<TextColor>,
    placeholder: &str,
    default_bold: bool,
    default_italic: bool,
    selection: Option<Range<usize>>,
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

    let highlights = match selection.filter(|sel| sel.start < sel.end && sel.end <= full.len()) {
        Some(sel) => overlay_background(highlights, sel, theme::tint_warm()),
        None => highlights,
    };
    StyledText::new(full).with_highlights(highlights)
}

/// Adds `background` over `range` to sorted, non-overlapping highlights, splitting the ones
/// it crosses and filling the gaps, so the result stays sorted and non-overlapping.
fn overlay_background(
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    background: gpui::Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let selected = |style: HighlightStyle| HighlightStyle {
        background_color: Some(background),
        ..style
    };
    let mut out = Vec::with_capacity(highlights.len() + 3);
    let mut covered = range.start;
    for (span, style) in highlights {
        let gap_end = span.start.min(range.end);
        if gap_end > covered {
            out.push((covered..gap_end, selected(HighlightStyle::default())));
        }
        let inside = span.start.max(range.start)..span.end.min(range.end);
        if inside.start < inside.end {
            if span.start < inside.start {
                out.push((span.start..inside.start, style));
            }
            out.push((inside.clone(), selected(style)));
            if inside.end < span.end {
                out.push((inside.end..span.end, style));
            }
        } else {
            out.push((span.clone(), style));
        }
        covered = covered.max(span.end);
    }
    if covered < range.end {
        out.push((covered..range.end, selected(HighlightStyle::default())));
    }
    out
}

const CALC_PILL_HEIGHT: f32 = 22.0;
/// Space between a line's last character and its result pill.
const CALC_PILL_GAP: f32 = 8.0;

/// gpui-component's input wraps text 10px short of its width; unfocused text keeps the same
/// margin so a block does not re-wrap the moment it is clicked.
const INPUT_RIGHT_MARGIN: f32 = 10.0;

/// Room for rounding so a line measured to fit never wraps its last word.
const NATURAL_WIDTH_SLACK: f32 = 2.0;

/// `runs` as one string plus gpui runs carrying the weight and slant they are rendered with,
/// so measurements wrap exactly where the painted text does.
fn shaping_runs(runs: &[TextRun], bold: bool, italic: bool) -> (SharedString, Vec<gpui::TextRun>) {
    let mut text = String::new();
    let mut shaped = Vec::with_capacity(runs.len());
    for run in runs.iter().filter(|run| !run.text.is_empty()) {
        text.push_str(&run.text);
        let mut font = gpui::font(theme::FONT_SANS);
        if bold || run.marks.bold {
            font.weight = FontWeight::BOLD;
        }
        if italic || run.marks.italic {
            font.style = FontStyle::Italic;
        }
        shaped.push(gpui::TextRun {
            len: run.text.len(),
            font,
            color: theme::ink(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    (text.into(), shaped)
}

/// Unwrapped width of one line of `runs`.
fn natural_line_width(
    runs: &[TextRun],
    font_size: Pixels,
    bold: bool,
    italic: bool,
    window: &mut Window,
) -> Pixels {
    let (text, shaped) = shaping_runs(runs, bold, italic);
    if text.is_empty() {
        return px(0.);
    }
    window
        .text_system()
        .shape_line(text, font_size, &shaped, None)
        .width
}

/// Where one line of `runs` ends once wrapped `wrap_width` wide: the trailing edge of its
/// last character, relative to the text's top-left corner.
fn wrapped_line_end(
    runs: &[TextRun],
    font_size: Pixels,
    line_height: Pixels,
    bold: bool,
    italic: bool,
    wrap_width: Pixels,
    window: &mut Window,
) -> Option<Point<Pixels>> {
    let (text, shaped) = shaping_runs(runs, bold, italic);
    let len = text.len();
    if len == 0 {
        return None;
    }
    let lines = window
        .text_system()
        .shape_text(text, font_size, &shaped, Some(wrap_width), None)
        .ok()?;
    lines.first()?.position_for_index(len, line_height)
}

/// Widest a revealed formula gets inside its pill before it is truncated.
const CALC_PILL_EXPRESSION_MAX: f32 = 360.0;

/// What a result pill shows: its label and, once revealed, the formula behind it.
pub(super) struct PillParts {
    pub label: String,
    pub expression: Option<SharedString>,
}

/// The link target of the run containing byte `offset`, if that run is a link.
pub(super) fn link_at_offset(runs: &[TextRun], offset: usize) -> Option<String> {
    let mut start = 0usize;
    for run in runs {
        let end = start + run.text.len();
        if offset >= start && offset < end {
            return run.marks.link.clone();
        }
        start = end;
    }
    None
}

/// `[!tip] ` (typed at the start of a block or a quote) opens an Obsidian callout.
pub(super) fn callout_shortcut(text: &str) -> Option<String> {
    let rest = text.strip_prefix("> ").unwrap_or(text).strip_prefix("[!")?;
    let (kind, _) = rest.split_once("] ")?;
    (!kind.is_empty() && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then(|| kind.to_ascii_lowercase())
}

/// Language of a lone opening fence line (```` ``` ```` or ```` ```rust ````).
pub(super) fn fence_language(text: &str) -> Option<String> {
    let language = text.trim_end().strip_prefix("```")?.trim();
    language
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'+' | b'#'))
        .then(|| language.to_owned())
}

/// Checks if the user just typed a Markdown block shortcut prefix (like `# `, `- `, `1. `, `[] `, `> `, ```` ``` ````).
pub(super) fn detect_markdown_shortcut(text: &str) -> Option<(BlockConversion, String)> {
    if callout_shortcut(text).is_some() {
        let rest = text.split_once("] ").map_or("", |(_, rest)| rest);
        return Some((BlockConversion::Callout, rest.to_owned()));
    }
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
            self.status.set_error(super::error_text::localize(&*error));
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
            self.status.set_info(t!("editor.undone"));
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
            self.status.set_info(t!("editor.redone"));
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
            self.enter_block_selection(vec![id], window, cx);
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
        self.reveal_block(id);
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
            .is_some_and(|b| b.is_text_block() && block_conversion_of(&b.kind).is_some())
            && let Some((conversion, mut rest)) = detect_markdown_shortcut(&new_text)
            && self
                .blocks
                .doc
                .get(block_id)
                .and_then(|b| block_conversion_of(&b.kind))
                != Some(conversion)
        {
            self.push_block_undo();
            if let Some(block) = self.blocks.doc.get_mut(block_id) {
                block.convert_to(conversion);
                if let BlockKind::Code { language, .. } = &mut block.kind {
                    *language = std::mem::take(&mut rest);
                }
                if let BlockKind::Callout { callout, .. } = &mut block.kind
                    && let Some(kind) = callout_shortcut(&new_text)
                {
                    *callout = kind;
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
        let boundary = self
            .blocks
            .plain_boundary
            .take()
            .filter(|(id, _)| *id == block_id)
            .map(|(_, offset)| offset);
        let mut changed = match (boundary, self.blocks.doc.get_mut(block_id)) {
            (Some(offset), Some(block)) if block.runs().is_some() => {
                let runs = block.runs_mut().expect("text block");
                let updated =
                    notes_domain::update_plain_text_with_boundary(runs, &new_text, Some(offset));
                let changed = updated != *runs;
                *runs = updated;
                changed
            }
            (_, Some(block)) => block.set_plain_text(&new_text),
            _ => false,
        };

        if self.autoformat_inline_in_block(block_id, &new_text, window, cx) {
            changed = true;
        }

        // A closed `[[Title]]` for an existing note becomes a link (Obsidian).
        if new_text.contains("]]") && self.link_wikilinks_in_block(block_id, window, cx) {
            changed = true;
        }

        // Update slash command menu state
        let caret = self.blocks.active_input.read(cx).cursor();
        let slash = slash_query(&new_text, caret).filter(|_| {
            self.blocks
                .doc
                .get(block_id)
                .is_some_and(|b| b.is_text_block())
        });
        if self
            .blocks
            .slash_dismissed
            .is_some_and(|dismissed| Some(dismissed) != slash.map(|(start, _)| (block_id, start)))
        {
            self.blocks.slash_dismissed = None;
        }
        if let Some((start, query)) = slash
            && self.blocks.slash_dismissed != Some((block_id, start))
        {
            let selected = self
                .blocks
                .slash_menu
                .as_ref()
                .filter(|m| m.block_id == block_id && m.query == query)
                .map_or(0, |m| m.selected);
            let mut menu = SlashMenuState {
                block_id,
                query: query.to_owned(),
                selected,
                start,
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

    /// Applies `**bold**`-style autoformat when the user just typed a closing marker. The
    /// literal text stays one Cmd+Z away, as in Notion.
    fn autoformat_inline_in_block(
        &mut self,
        block_id: BlockId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let cursor = self.blocks.active_input.read(cx).cursor();
        let closes_marker = text[..cursor.min(text.len())].ends_with(['*', '_', '`', '~', '=']);
        if !closes_marker {
            return false;
        }
        let Some(runs) = self.blocks.doc.get(block_id).and_then(Block::runs) else {
            return false;
        };
        let Some((formatted, caret)) = notes_domain::autoformat_inline(runs, cursor) else {
            return false;
        };
        self.push_block_undo();
        if let Some(block_runs) = self.blocks.doc.get_mut(block_id).and_then(Block::runs_mut) {
            *block_runs = formatted;
        }
        let plain = self
            .blocks
            .doc
            .get(block_id)
            .map(Block::plain_text)
            .unwrap_or_default();
        self.blocks.syncing_input = true;
        self.blocks.active_input.update(cx, |input, cx| {
            input.set_value(plain.clone(), window, cx);
            let position = input.text().offset_to_position(caret);
            input.set_cursor_position(position, window, cx);
        });
        self.blocks.syncing_input = false;
        self.blocks.plain_boundary = Some((block_id, caret));
        true
    }

    fn wikilink_target(&self, title: &str) -> Option<String> {
        self.state
            .note_by_title(title)
            .map(|id| format!("dendrite:{}", id.0))
    }

    /// Converts closed `[[Title]]` in the focused block into links, keeping the caret after
    /// the converted text. Returns true when the block changed.
    fn link_wikilinks_in_block(
        &mut self,
        block_id: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(runs) = self.blocks.doc.get(block_id).and_then(Block::runs) else {
            return false;
        };
        let Some(linked) = notes_domain::link_wikilinks(runs, &|title| self.wikilink_target(title))
        else {
            return false;
        };
        let before_len = notes_domain::runs_plain_text(runs).len();
        let after = notes_domain::runs_plain_text(&linked);
        if let Some(block_runs) = self.blocks.doc.get_mut(block_id).and_then(Block::runs_mut) {
            *block_runs = linked;
        }
        let cursor = self.blocks.active_input.read(cx).cursor();
        let cursor = cursor
            .saturating_sub(before_len - after.len())
            .min(after.len());
        self.blocks.syncing_input = true;
        self.blocks.active_input.update(cx, |input, cx| {
            input.set_value(after.clone(), window, cx);
            let position = input.text().offset_to_position(cursor);
            input.set_cursor_position(position, window, cx);
        });
        self.blocks.syncing_input = false;
        true
    }

    fn clear_block_completion(&mut self) {
        self.links = None;
        self.link_range = None;
        self.mention_selected = 0;
        self.blocks.slash_menu = None;
    }

    fn update_block_mentions(&mut self, text: &str, cursor: usize) {
        if let Some(range) = super::mention_at(text, cursor) {
            let query = super::mention_query(text, range.clone());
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
        let value = input.value();
        if super::mention_at(value.as_ref(), input.cursor()) != Some(range.clone()) {
            cx.notify();
            return false;
        }
        // `[[query` may be followed by auto-closed brackets; replace them too.
        let mut range = range;
        if value[range.start..].starts_with("[[") && value[range.end..].starts_with("]]") {
            range.end += 2;
        }
        // Insert the page title as a link run (like Notion's page mention) followed by a plain
        // space so typing continues outside the link.
        let title = crate::app_state::display_title(&candidate.title);
        let replacement = format!("{title} ");
        self.push_block_undo();
        self.blocks.active_input.update(cx, |input, cx| {
            let rope = input.text();
            let u16_range =
                rope.offset_to_offset_utf16(range.start)..rope.offset_to_offset_utf16(range.end);
            input.replace_text_in_range(Some(u16_range), &replacement, window, cx);
        });
        self.on_active_block_input_change(window, cx);
        if let Some(block_id) = self.blocks.focused_block {
            let link = range.start..range.start + title.len();
            self.blocks.doc.apply_mark(
                block_id,
                link,
                MarkAction::SetLink(Some(format!("dendrite:{}", candidate.id.0))),
            );
            self.commit_block_document(window, cx);
        }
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
        let mut block_id = menu.block_id;
        self.push_block_undo();
        // Drop the `/query` text, keeping whatever else the block holds.
        let remaining = self.blocks.doc.get(block_id).map(|block| {
            let mut text = block.plain_text();
            let end = (menu.start + 1 + menu.query.len()).min(text.len());
            if text
                .get(menu.start..end)
                .is_some_and(|s| s.starts_with('/'))
            {
                text.replace_range(menu.start..end, "");
                // `hello /h2` leaves `hello`, not `hello `.
                if menu.start == text.len() {
                    text.truncate(text.trim_end().len());
                }
            }
            text
        });
        let remaining = remaining.unwrap_or_default();
        if let Some(block) = self.blocks.doc.get_mut(block_id) {
            block.set_plain_text(&remaining);
        }
        // `/` typed after text: the command acts on a new block below (Notion).
        if !remaining.is_empty() && menu.start > 0 && !matches!(action, SlashAction::AskLiveView) {
            block_id = self
                .blocks
                .doc
                .insert_block_after(Some(block_id), Block::paragraph(""));
        }
        let caret = if menu.start == 0 {
            0
        } else {
            menu.start.min(remaining.len())
        };

        match action {
            SlashAction::Convert(conversion) => {
                if let Some(block) = self.blocks.doc.get_mut(block_id) {
                    block.convert_to(conversion);
                }
                let caret = if block_id == menu.block_id { caret } else { 0 };
                self.focus_block(block_id, Some(caret), window, cx);
            }
            SlashAction::InsertTable if block_id == menu.block_id && !remaining.is_empty() => {
                let table = Block::table(
                    vec![
                        t!("editor.table_item"),
                        t!("editor.table_value"),
                    ],
                    vec![vec!["".into(), "".into()]],
                );
                let table_id = self.blocks.doc.insert_block_after(Some(block_id), table);
                let next_id = self
                    .blocks
                    .doc
                    .insert_block_after(Some(table_id), Block::paragraph(""));
                self.focus_block(next_id, Some(0), window, cx);
            }
            SlashAction::InsertDivider if block_id == menu.block_id && !remaining.is_empty() => {
                let divider = self
                    .blocks
                    .doc
                    .insert_block_after(Some(block_id), Block::divider());
                let next_id = self
                    .blocks
                    .doc
                    .insert_block_after(Some(divider), Block::paragraph(""));
                self.focus_block(next_id, Some(0), window, cx);
            }
            SlashAction::InsertTable => {
                if let Some(block) = self.blocks.doc.get_mut(block_id) {
                    block.kind = BlockKind::Table {
                        headers: vec![
                            t!("editor.table_item"),
                            t!("editor.table_value"),
                        ],
                        rows: vec![vec!["".into(), "".into()]],
                    };
                }
                // Keep a text block after the table so typing continues somewhere visible.
                let next_id = self
                    .blocks
                    .doc
                    .insert_block_after(Some(block_id), Block::paragraph(""));
                self.focus_block(next_id, Some(0), window, cx);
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
                self.views_panel = true;
                self.ask.update(cx, |input, cx| input.focus(window, cx));
            }
            SlashAction::InsertImage => {
                // An empty block is replaced by the image; otherwise it goes below.
                self.pick_images(Some(block_id), window, cx);
            }
        }
        self.commit_block_document(window, cx);
    }

    fn handle_block_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        let images = Self::clipboard_images(cx);
        if !images.is_empty() {
            window.prevent_default();
            cx.stop_propagation();
            self.insert_images(images, Some(block_id), window, cx);
            return;
        }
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
        // Pasting a URL over selected text links it (Notion, Obsidian).
        let url = markdown.trim();
        if !selection.is_empty()
            && !url.contains(char::is_whitespace)
            && ["http://", "https://", "mailto:", "dendrite:"]
                .iter()
                .any(|scheme| url.starts_with(scheme))
        {
            window.prevent_default();
            cx.stop_propagation();
            self.push_block_undo();
            if self.blocks.doc.apply_mark(
                block_id,
                selection,
                MarkAction::SetLink(Some(url.to_owned())),
            ) {
                self.commit_block_document(window, cx);
            }
            return;
        }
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
            let titles: Vec<(String, String)> = self
                .state
                .note_headers()
                .iter()
                .filter(|h| !h.title.trim().is_empty())
                .map(|h| (h.title.to_lowercase(), format!("dendrite:{}", h.id.0)))
                .collect();
            self.blocks.doc.link_wikilinks(&|title| {
                let title = title.to_lowercase();
                titles
                    .iter()
                    .find(|(t, _)| *t == title)
                    .map(|(_, target)| target.clone())
            });
            self.focus_block(focus, Some(cursor), window, cx);
            self.commit_block_document(window, cx);
        }
    }

    /// Byte offset under `position` in an unfocused text block, from the last painted layout.
    fn text_offset_at(&self, block_id: BlockId, position: Point<Pixels>) -> Option<usize> {
        let layouts = self.blocks.text_layouts.borrow();
        let lines = layouts.get(&block_id)?;
        let (start, layout, placeholder) = lines
            .iter()
            .find(|(_, layout, _)| position.y < layout.bounds().bottom())
            .or_else(|| lines.last())?;
        if *placeholder {
            return Some(*start);
        }
        let local = match layout.index_for_position(position) {
            Ok(index) | Err(index) => index,
        };
        Some(start + local)
    }

    /// Mouse click on an unfocused text block: follows links (page links open the note, web
    /// links open in the browser) and otherwise places the caret where the user clicked.
    pub(super) fn click_block_text(
        &mut self,
        block_id: BlockId,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = event
            .mouse_position()
            .and_then(|position| self.text_offset_at(block_id, position));
        let link = offset.and_then(|offset| {
            let runs = self.blocks.doc.get(block_id)?.runs()?;
            link_at_offset(runs, offset)
        });
        if let Some(link) = link {
            if let Some(id) = link
                .strip_prefix("dendrite:")
                .and_then(|raw| uuid::Uuid::parse_str(raw).ok())
            {
                self.navigate_to(notes_domain::NoteId(id), true, window, cx);
            } else {
                cx.open_url(&link);
            }
            return;
        }
        if event.modifiers().shift && self.blocks.focused_block.is_some() {
            self.select_block_click(block_id, true, false);
            window.focus(&self.blocks.selection_focus);
            cx.notify();
            return;
        }
        // The press already focused this block (and may have started a text selection).
        if self.blocks.focused_block == Some(block_id)
            && self
                .blocks
                .active_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return;
        }
        self.focus_block(block_id, offset, window, cx);
    }

    /// Mouse press on an unfocused text block: starts a text drag-selection there. The block
    /// is only focused on release (by the click, or with the dragged range selected), since its
    /// text input does not exist until then. Links and modified clicks stay on click.
    pub(super) fn press_block_text(&mut self, block_id: BlockId, event: &gpui::MouseDownEvent) {
        if event.modifiers.shift || event.modifiers.secondary() || event.click_count > 1 {
            return;
        }
        let Some(offset) = self.text_offset_at(block_id, event.position) else {
            return;
        };
        let is_link = self
            .blocks
            .doc
            .get(block_id)
            .and_then(|block| block.runs())
            .and_then(|runs| link_at_offset(runs, offset))
            .is_some();
        if !is_link {
            self.blocks.pointer_drag = Some(PointerDrag {
                origin: block_id,
                blocks: false,
                text: Some((offset, offset)),
            });
        }
    }

    /// Left-button press anywhere on a block row: remembers it as the origin of a drag.
    fn press_block_row(&mut self, block_id: BlockId, event: &gpui::MouseDownEvent) {
        if event.modifiers.shift || event.modifiers.secondary() {
            return;
        }
        // The text press (handled first, by the text itself) already set the drag up.
        if self
            .blocks
            .pointer_drag
            .is_some_and(|drag| drag.origin == block_id && drag.text.is_some())
        {
            return;
        }
        self.blocks.pointer_drag = Some(PointerDrag {
            origin: block_id,
            blocks: false,
            text: None,
        });
    }

    /// Mouse moved over a block row. While a drag that started on another block is held, the
    /// text selection turns into a selection of every block between the origin and here
    /// (Notion); moving back keeps just the origin block selected.
    pub(super) fn drag_over_block(
        &mut self,
        block_id: BlockId,
        event: &gpui::MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.blocks.pointer_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.blocks.pointer_drag = None;
            return;
        }
        if block_id == drag.origin && !drag.blocks {
            if let Some((anchor, head)) = drag.text
                && let Some(next) = self.text_offset_at(block_id, event.position)
                && next != head
            {
                self.blocks.pointer_drag = Some(PointerDrag {
                    text: Some((anchor, next)),
                    ..drag
                });
                cx.notify();
            }
            return;
        }
        let (Some(from), Some(to)) = (
            self.blocks.doc.index_of(drag.origin),
            self.blocks.doc.index_of(block_id),
        ) else {
            return;
        };
        let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
        let ids: Vec<BlockId> = self.blocks.doc.blocks[lo..=hi]
            .iter()
            .map(|block| block.id)
            .collect();
        if drag.blocks && self.blocks.selected_blocks == ids {
            return;
        }
        if !drag.blocks {
            // Leaving the block drops the half-made text selection.
            self.blocks.pointer_down = false;
            self.blocks
                .active_input
                .update(cx, |input, cx| input.unselect(window, cx));
            self.blocks.pointer_drag = Some(PointerDrag {
                blocks: true,
                text: None,
                ..drag
            });
        }
        self.enter_block_selection(ids, window, cx);
        self.blocks.selection_anchor = Some(drag.origin);
        self.blocks.selection_head = Some(block_id);
    }

    /// Mouse released: a text range dragged on an unfocused block becomes the input's selection.
    fn release_pointer_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.blocks.pointer_drag.take() else {
            return;
        };
        let Some(range) = drag.text_selection(drag.origin) else {
            return;
        };
        self.focus_block(drag.origin, Some(range.start), window, cx);
        if self.blocks.focused_block != Some(drag.origin) {
            return;
        }
        self.blocks.active_input.update(cx, |input, cx| {
            let value = input.value();
            let Some(selected) = value.get(range.clone()) else {
                return;
            };
            let text = input.text();
            let utf16 =
                text.offset_to_offset_utf16(range.start)..text.offset_to_offset_utf16(range.end);
            // gpui-component has no public "select range": re-insert the same text as marked
            // text, which leaves exactly that range selected (`0..0` is relative to its ends),
            // then drop the IME mark. The text is unchanged, so no Change event is emitted.
            input.replace_and_mark_text_in_range(Some(utf16), selected, Some(0..0), window, cx);
            input.unmark_text(window, cx);
        });
        cx.notify();
    }

    /// Enters Notion-style block selection: the given blocks are highlighted and keyboard focus
    /// leaves the text input so arrows, Enter, Backspace and copy act on whole blocks.
    pub(super) fn enter_block_selection(
        &mut self,
        ids: Vec<BlockId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_block_completion();
        self.blocks.block_menu = None;
        self.blocks.selection_anchor = ids.first().copied();
        self.blocks.selection_head = ids.last().copied();
        self.blocks.selected_blocks = ids;
        window.focus(&self.blocks.selection_focus);
        cx.notify();
    }

    fn selected_blocks_markdown(&self) -> String {
        let ids = self.blocks.ordered_selection();
        BlockDocument {
            blocks: self
                .blocks
                .doc
                .blocks
                .iter()
                .filter(|block| ids.contains(&block.id))
                .cloned()
                .collect(),
            ..BlockDocument::empty()
        }
        .without_ephemeral_views()
        .to_markdown()
    }

    /// Keys while blocks are selected and the text input is not focused. Returns true when
    /// the key was handled.
    fn handle_selection_key(
        &mut self,
        key: &str,
        mods: &gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let cmd = mods.secondary();
        match key {
            "escape" => {
                self.blocks.selected_blocks.clear();
                self.blocks.selection_anchor = None;
                self.blocks.selection_head = None;
                cx.notify();
            }
            "up" | "down" if mods.shift && !cmd => {
                self.extend_block_selection(if key == "up" { -1 } else { 1 });
                cx.notify();
            }
            "up" | "down" if !cmd && !mods.alt => {
                let dir = if key == "up" { -1 } else { 1 };
                let ordered = self.blocks.ordered_selection();
                let edge = if dir < 0 {
                    ordered.first()
                } else {
                    ordered.last()
                };
                let next = edge
                    .and_then(|id| self.blocks.doc.index_of(*id))
                    .and_then(|idx| {
                        let target = idx as isize + dir;
                        (target >= 0)
                            .then(|| self.blocks.doc.blocks.get(target as usize))
                            .flatten()
                    })
                    .map(|block| block.id)
                    .or_else(|| edge.copied());
                if let Some(id) = next {
                    self.enter_block_selection(vec![id], window, cx);
                }
            }
            "enter" if !cmd && !mods.shift => {
                if let Some(&id) = self.blocks.ordered_selection().last() {
                    self.blocks.selected_blocks.clear();
                    self.focus_block(id, None, window, cx);
                }
            }
            "backspace" | "delete" => {
                let ordered = self.blocks.ordered_selection();
                let neighbour = ordered
                    .first()
                    .and_then(|id| self.blocks.doc.index_of(*id))
                    .and_then(|idx| idx.checked_sub(1))
                    .and_then(|idx| self.blocks.doc.blocks.get(idx))
                    .map(|block| block.id);
                self.delete_selected_blocks(window, cx);
                if let Some(id) = neighbour.filter(|id| self.blocks.doc.get(*id).is_some()) {
                    self.focus_block(id, None, window, cx);
                } else {
                    self.sync_focused_block_input(window, cx);
                    if let Some(id) = self.blocks.focused_block {
                        self.focus_block(id, Some(0), window, cx);
                    }
                }
            }
            "tab" => {
                let ids = self.blocks.ordered_selection();
                let before = self.blocks.doc.clone();
                if self
                    .blocks
                    .doc
                    .indent_blocks(&ids, if mods.shift { -1 } else { 1 })
                {
                    self.blocks.history.push_before_edit(before);
                    self.commit_block_document(window, cx);
                }
            }
            "a" if cmd => {
                let all = self
                    .blocks
                    .doc
                    .blocks
                    .iter()
                    .map(|block| block.id)
                    .collect();
                self.enter_block_selection(all, window, cx);
            }
            "c" | "x" if cmd => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    self.selected_blocks_markdown(),
                ));
                if key == "x" {
                    self.delete_selected_blocks(window, cx);
                    self.sync_focused_block_input(window, cx);
                    if let Some(id) = self.blocks.focused_block {
                        self.focus_block(id, None, window, cx);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// The non-empty text selection (UTF-8 byte range) in the focused text block, if any.
    pub(super) fn active_text_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(BlockId, Range<usize>)> {
        let id = self.blocks.focused_block?;
        if !self.blocks.doc.get(id)?.is_text_block()
            || !self
                .blocks
                .active_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return None;
        }
        self.blocks
            .active_input
            .update(cx, |input, cx| {
                let selected = input.selected_text_range(false, window, cx)?.range;
                let rope = input.text();
                let range = rope.offset_utf16_to_offset(selected.start)
                    ..rope.offset_utf16_to_offset(selected.end);
                (!range.is_empty()).then_some(range)
            })
            .map(|range| (id, range))
    }

    pub(super) fn handle_block_enter(
        &mut self,
        event: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.secondary {
            // Cmd+Enter toggles the focused to-do (Notion).
            if let Some(block_id) = self.blocks.focused_block
                && self
                    .blocks
                    .doc
                    .get(block_id)
                    .is_some_and(|b| matches!(b.kind, BlockKind::Checklist { .. }))
            {
                window.prevent_default();
                cx.stop_propagation();
                self.push_block_undo();
                self.blocks.doc.toggle_checklist(block_id, None);
                self.commit_block_document(window, cx);
            }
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
        // ```lang + Enter opens a code block (Notion/Obsidian).
        if let Some(language) = self.blocks.doc.get(block_id).and_then(|block| {
            matches!(block.kind, BlockKind::Paragraph { .. })
                .then(|| block.plain_text())
                .and_then(|text| fence_language(&text))
        }) {
            window.prevent_default();
            cx.stop_propagation();
            self.push_block_undo();
            if let Some(block) = self.blocks.doc.get_mut(block_id) {
                *block = Block {
                    id: block.id,
                    kind: BlockKind::Code {
                        language,
                        code: String::new(),
                    },
                    color: block.color,
                };
            }
            self.focus_block(block_id, Some(0), window, cx);
            self.commit_block_document(window, cx);
            return;
        }
        if self
            .blocks
            .doc
            .get(block_id)
            .is_some_and(|b| matches!(b.kind, BlockKind::Code { .. }))
        {
            return;
        }
        let (cursor, selection) = self.blocks.active_input.update(cx, |input, cx| {
            let selected = input.selected_text_range(false, window, cx);
            let rope = input.text();
            let selection = selected
                .map(|sel| {
                    rope.offset_utf16_to_offset(sel.range.start)
                        ..rope.offset_utf16_to_offset(sel.range.end)
                })
                .filter(|range| !range.is_empty());
            (input.cursor(), selection)
        });
        self.push_block_undo();
        // Enter replaces the selected text, then splits at the selection start.
        let cursor = if let Some(selection) = selection
            && let Some(block) = self.blocks.doc.get_mut(block_id)
        {
            let mut text = block.plain_text();
            if selection.end <= text.len() {
                text.replace_range(selection.clone(), "");
                block.set_plain_text(&text);
            }
            selection.start
        } else {
            cursor
        };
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
        // Cmd on macOS, Ctrl elsewhere; Ctrl on macOS keeps its Cocoa meaning (Ctrl+D etc.).
        let cmd = mods.secondary();
        let input_focused = self
            .blocks
            .active_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);

        if !input_focused
            && !self.blocks.selected_blocks.is_empty()
            && self.blocks.block_menu.is_none()
            && !(cmd && matches!(key, "z" | "d"))
            && !(cmd && mods.alt && turn_into_shortcut(key).is_some())
            && !((cmd || mods.alt) && mods.shift && matches!(key, "up" | "down"))
            && self.handle_selection_key(key, mods, window, cx)
        {
            cx.stop_propagation();
            return;
        }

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

        // Cmd+Option+0..8 turns the focused or selected blocks into another type (Notion).
        if cmd
            && mods.alt
            && !mods.shift
            && let Some(conversion) = turn_into_shortcut(key)
        {
            let targets = self.action_target_blocks();
            if !targets.is_empty() {
                cx.stop_propagation();
                self.push_block_undo();
                if self.blocks.doc.convert_blocks(&targets, conversion) {
                    if let Some(focused) = self.blocks.focused_block
                        && targets.contains(&focused)
                    {
                        let cursor = self.blocks.active_input.read(cx).cursor();
                        self.focus_block(focused, Some(cursor), window, cx);
                    }
                    self.commit_block_document(window, cx);
                }
                return;
            }
        }

        // Cmd+Shift+S strikethrough, Cmd+Shift+H highlight (Notion / Obsidian).
        if cmd && mods.shift && !mods.alt && matches!(key, "s" | "h") {
            let action = if key == "s" {
                MarkAction::ToggleStrikethrough
            } else {
                MarkAction::ToggleHighlight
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
        if (mods.alt || cmd)
            && mods.shift
            && matches!(key, "up" | "down")
            && self.move_focused_blocks(if key == "up" { -1 } else { 1 }, window, cx)
        {
            cx.stop_propagation();
            return;
        }

        // Slash menu keyboard navigation
        if let Some(menu) = self.blocks.slash_menu.as_mut() {
            let count = menu.filtered().len();
            if key == "escape" {
                self.blocks.slash_dismissed = Some((menu.block_id, menu.start));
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
            if matches!(key, "up" | "down") && !cmd && !mods.alt && !mods.shift {
                let dir = if key == "up" { -1 } else { 1 };
                let anchor = self
                    .blocks
                    .selected_blocks
                    .last()
                    .copied()
                    .or(self.blocks.focused_block);
                if let Some(id) = anchor
                    && let Some(next_id) = self.adjacent_text_block(id, dir)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    let offset = if dir < 0 { None } else { Some(0) };
                    self.focus_block(next_id, offset, window, cx);
                    return;
                }
            }
            if key == "enter"
                && !cmd
                && !mods.alt
                && !mods.shift
                && let Some(&id) = self.blocks.selected_blocks.first()
                && self
                    .blocks
                    .doc
                    .get(id)
                    .is_some_and(|b| b.is_text_block() || matches!(b.kind, BlockKind::Code { .. }))
            {
                window.prevent_default();
                cx.stop_propagation();
                self.focus_block(id, None, window, cx);
                return;
            }
        }

        // Focused text block navigation & editing (fallback when not consumed by Input actions)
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
        if key == "tab"
            && !cmd
            && self.try_indent_focused_list(if mods.shift { -1 } else { 1 }, window, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }

        // Up / Down arrows cross block boundaries smoothly
        if matches!(key, "up" | "down")
            && !cmd
            && !mods.alt
            && !mods.shift
            && self.try_navigate_vertical(block_id, if key == "up" { -1 } else { 1 }, window, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn cursor_vertical_edges(&self, window: &mut Window, cx: &mut Context<Self>) -> (bool, bool) {
        self.blocks.active_input.update(cx, |input, cx| {
            let cursor = input.cursor();
            let rope = input.text();
            let row = rope.offset_to_point(cursor).row;
            let last_row = rope.offset_to_point(rope.len()).row;
            let cursor_utf16 = rope.offset_to_offset_utf16(cursor);
            let len_utf16 = rope.offset_to_offset_utf16(rope.len());

            if let (Some(cur_b), Some(first_b), Some(last_b)) = (
                input.bounds_for_range(cursor_utf16..cursor_utf16, Bounds::default(), window, cx),
                input.bounds_for_range(0..0, Bounds::default(), window, cx),
                input.bounds_for_range(len_utf16..len_utf16, Bounds::default(), window, cx),
            ) {
                let tol = (cur_b.size.height * 0.5).max(px(4.));
                let at_first = (cur_b.origin.y - first_b.origin.y).abs() <= tol;
                let at_last = (last_b.origin.y - cur_b.origin.y).abs() <= tol;
                return (at_first, at_last);
            }
            (row == 0, row >= last_row)
        })
    }

    fn try_navigate_vertical(
        &mut self,
        block_id: BlockId,
        dir: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (at_first, at_last) = self.cursor_vertical_edges(window, cx);
        let target = if dir < 0 && at_first {
            self.adjacent_text_block(block_id, -1)
        } else if dir > 0 && at_last {
            self.adjacent_text_block(block_id, 1)
        } else {
            None
        };
        let Some(target) = target else {
            return false;
        };
        // Keep the caret's column across blocks (Notion, Obsidian), remembering the goal
        // column while the user keeps pressing ↑/↓ through shorter lines.
        let goal_x = self.vertical_goal_x(block_id, window, cx);
        let offset = goal_x
            .and_then(|x| self.offset_on_edge_line(target, x, dir < 0))
            .or((dir > 0).then_some(0));
        self.focus_block(target, offset, window, cx);
        if let Some(x) = goal_x {
            let cursor = self.blocks.active_input.read(cx).cursor();
            self.blocks.vertical_goal = Some((target, cursor, x));
        }
        true
    }

    /// Horizontal caret position, relative to the text origin, to aim for in another block.
    fn vertical_goal_x(
        &self,
        block_id: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Pixels> {
        let cursor = self.blocks.active_input.read(cx).cursor();
        if let Some((id, offset, x)) = self.blocks.vertical_goal
            && id == block_id
            && offset == cursor
        {
            return Some(x);
        }
        self.blocks.active_input.update(cx, |input, cx| {
            let at = input.text().offset_to_offset_utf16(cursor);
            input
                .bounds_for_range(at..at, Bounds::default(), window, cx)
                .map(|bounds| bounds.origin.x)
        })
    }

    /// Byte offset at `x` on the first (or last) painted line of an unfocused text block.
    fn offset_on_edge_line(&self, block_id: BlockId, x: Pixels, last: bool) -> Option<usize> {
        let layouts = self.blocks.text_layouts.borrow();
        let lines = layouts.get(&block_id)?;
        let (start, layout, placeholder) = if last { lines.last()? } else { lines.first()? };
        if *placeholder {
            return Some(*start);
        }
        let bounds = layout.bounds();
        let y = if last {
            bounds.bottom() - px(2.)
        } else {
            bounds.top() + px(2.)
        };
        // `x` is relative to the text origin (as the input reports its caret).
        let local = match layout.index_for_position(point(bounds.left() + x, y)) {
            Ok(index) | Err(index) => index,
        };
        Some(start + local)
    }

    fn try_indent_focused_list(
        &mut self,
        delta: i8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(block_id) = self.blocks.focused_block else {
            return false;
        };
        let is_list = self.blocks.doc.get(block_id).is_some_and(|b| {
            matches!(
                b.kind,
                BlockKind::BulletedList { .. }
                    | BlockKind::NumberedList { .. }
                    | BlockKind::Checklist { .. }
            )
        });
        if !is_list {
            return false;
        }
        self.push_block_undo();
        if self.blocks.doc.indent_blocks(&[block_id], delta) {
            self.commit_block_document(window, cx);
        }
        true
    }

    fn handle_block_move_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.blocks.slash_menu.as_mut() {
            let count = menu.filtered().len();
            if count > 0 {
                menu.selected = if menu.selected == 0 {
                    count - 1
                } else {
                    menu.selected - 1
                };
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if let Some(links) = self.links.as_ref()
            && !links.is_empty()
        {
            self.mention_selected = if self.mention_selected == 0 {
                links.len() - 1
            } else {
                self.mention_selected - 1
            };
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(block_id) = self.blocks.focused_block
            && self.try_navigate_vertical(block_id, -1, window, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn handle_block_move_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.blocks.slash_menu.as_mut() {
            let count = menu.filtered().len();
            if count > 0 {
                menu.selected = (menu.selected + 1) % count;
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if let Some(links) = self.links.as_ref()
            && !links.is_empty()
        {
            self.mention_selected = (self.mention_selected + 1) % links.len();
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(block_id) = self.blocks.focused_block
            && self.try_navigate_vertical(block_id, 1, window, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn handle_block_move_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        let at_start_no_sel = self.blocks.active_input.update(cx, |input, cx| {
            input.cursor() == 0
                && input
                    .selected_text_range(false, window, cx)
                    .is_none_or(|sel| sel.range.is_empty())
        });
        if at_start_no_sel && let Some(prev_id) = self.adjacent_text_block(block_id, -1) {
            window.prevent_default();
            cx.stop_propagation();
            self.focus_block(prev_id, None, window, cx);
        }
    }

    fn handle_block_move_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block_id) = self.blocks.focused_block else {
            return;
        };
        let at_end_no_sel = self.blocks.active_input.update(cx, |input, cx| {
            input.cursor() >= input.text().len()
                && input
                    .selected_text_range(false, window, cx)
                    .is_none_or(|sel| sel.range.is_empty())
        });
        if at_end_no_sel && let Some(next_id) = self.adjacent_text_block(block_id, 1) {
            window.prevent_default();
            cx.stop_propagation();
            self.focus_block(next_id, Some(0), window, cx);
        }
    }

    fn handle_block_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &self.blocks.slash_menu {
            self.blocks.slash_dismissed = Some((menu.block_id, menu.start));
        }
        if self.blocks.slash_menu.take().is_some()
            || self.blocks.block_menu.take().is_some()
            || self.links.take().is_some()
        {
            self.link_range = None;
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.blocks.selected_blocks.is_empty() {
            self.blocks.selected_blocks.clear();
            self.blocks.selection_anchor = None;
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(focused) = self.blocks.focused_block {
            window.prevent_default();
            cx.stop_propagation();
            self.enter_block_selection(vec![focused], window, cx);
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

    fn focused_block_is_code(&self) -> bool {
        self.blocks
            .focused_block
            .and_then(|id| self.blocks.doc.get(id))
            .is_some_and(|block| matches!(block.kind, BlockKind::Code { .. }))
    }

    /// Moves the selected blocks (or the focused one) by `delta`, keeping the caret.
    fn move_focused_blocks(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let targets = self.action_target_blocks();
        if targets.is_empty() {
            return false;
        }
        let before = self.blocks.doc.clone();
        if self.blocks.doc.move_blocks_by(&targets, delta) {
            self.blocks.typing = None;
            self.blocks.history.push_before_edit(before);
            self.commit_block_document(window, cx);
        }
        true
    }

    /// Delete at the end of a text block joins the next block into it (Notion/Obsidian).
    fn handle_block_forward_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.blocks.focused_block else {
            return;
        };
        if !self.blocks.doc.get(id).is_some_and(Block::is_text_block) {
            return;
        }
        let at_end = self.blocks.active_input.update(cx, |input, cx| {
            input.cursor() >= input.text().len()
                && input
                    .selected_text_range(false, window, cx)
                    .is_none_or(|sel| sel.range.is_empty())
        });
        if !at_end {
            return;
        }
        let before = self.blocks.doc.clone();
        if let Some((target, offset)) = self.blocks.doc.merge_with_next(id) {
            window.prevent_default();
            cx.stop_propagation();
            self.blocks.typing = None;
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

    /// Shift+↑ on the first line (or Shift+↓ on the last) once the text selection already
    /// reaches the block edge switches to selecting whole blocks, as Notion does.
    fn extend_text_selection_to_blocks(
        &mut self,
        dir: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(block_id) = self.blocks.focused_block else {
            return false;
        };
        let (at_first, at_last) = self.cursor_vertical_edges(window, cx);
        let at_edge = self.blocks.active_input.update(cx, |input, cx| {
            let len = input.text().offset_to_offset_utf16(input.text().len());
            let selected = input
                .selected_text_range(false, window, cx)
                .map(|sel| sel.range)
                .unwrap_or(0..0);
            if dir < 0 {
                selected.start == 0
            } else {
                selected.end >= len
            }
        });
        if !at_edge || (dir < 0 && !at_first) || (dir > 0 && !at_last) {
            return false;
        }
        self.enter_block_selection(vec![block_id], window, cx);
        self.extend_block_selection(dir);
        cx.notify();
        true
    }

    /// Shift+↑/↓ in a block: escalate to block selection at the edge, otherwise extend the
    /// text selection with the input's own action.
    fn block_select_vertical(&mut self, dir: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.extend_text_selection_to_blocks(dir, window, cx) {
            return;
        }
        let name = if dir < 0 {
            "ui::SelectUp"
        } else {
            "ui::SelectDown"
        };
        if let Ok(action) = cx.build_action(name, None) {
            window.dispatch_action(action, cx);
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
            .selection_head
            .filter(|head| self.blocks.selected_blocks.contains(head))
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
        self.blocks.selection_head = Some(self.blocks.doc.blocks[next_idx].id);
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
                self.blocks.selection_head = Some(id);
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
            self.blocks.selection_head = Some(id);
            return;
        }
        self.blocks.selected_blocks = vec![id];
        self.blocks.selection_anchor = Some(id);
        self.blocks.selection_head = Some(id);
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
        let block_menu_popover = self
            .blocks
            .block_menu
            .map(|menu| self.render_block_action_menu(menu, cx));
        let block_selection_toolbar = (self.blocks.block_menu.is_none()
            && !self.blocks.selected_blocks.is_empty())
        .then(|| self.render_block_selection_bar(cx));

        self.blocks.row_plans = plan_rows(
            &self.blocks.doc,
            &projection,
            &annotations,
            &rendered_code_blocks,
            &code_blocks,
        );
        for (index, block) in self.blocks.doc.blocks.iter().enumerate() {
            if self.has_context_pills(block.id) {
                // Context pills ride on the block's last line, after any calculation pill.
                let (global, local) = projection
                    .span_for_block(block.id)
                    .filter(|span| !span.lines.is_empty())
                    .map_or((0, 0), |span| (span.lines.end - 1, span.lines.len() - 1));
                self.blocks.row_plans[index]
                    .annotations
                    .push((local, context_slot(global, block.id)));
            }
        }
        let strip_lenses = self
            .state
            .view
            .is_none()
            .then(|| super::lens_origin::strip_lenses(self.collected_suggestions()))
            .unwrap_or_default();
        self.lens_marks = super::lens_origin::plan_lens_marks(
            &projection,
            &strip_lenses,
            self.blocks.doc.blocks.len(),
        );
        if strip_lenses.is_empty() {
            self.hovered_lens = None;
            self.lens_strip_hovered = false;
        }
        self.sync_block_list(cx);

        let collapsed_or_floating = match self.effective_lens_mode() {
            Some(inline::LensMode::Collapsed) => self.render_collapsed_view(window, cx),
            Some(inline::LensMode::Floating) => self.render_floating_view(
                editor_width,
                (px(self.content_pad_x), px(64.0), px(24.0)),
                window,
                cx,
            ),
            _ => None,
        };
        // Fill the pane edge to edge with padding that scales with its width, so blocks never
        // touch the borders on narrow windows and don't float in empty space on wide ones.
        self.content_pad_x = content_pad_x(editor_width);
        let suggestion_strip = self.render_suggestion_strip(strip_lenses, cx);

        div()
            .id("block-editor-root")
            .track_focus(&self.blocks.selection_focus)
            .capture_any_mouse_up(cx.listener(|this, _, window, cx| {
                this.release_pointer_drag(window, cx);
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.release_pointer_drag(window, cx)),
            )
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_block_key_down(event, window, cx);
            }))
            .when_some(suggestion_strip, |col, strip| col.child(strip))
            .child(
                list(
                    self.blocks.list.clone(),
                    cx.processor(|this, ix, window, cx| this.render_list_item(ix, window, cx)),
                )
                .flex_1()
                .min_h_0()
                .w_full()
                .pt_4(),
            )
            .when_some(block_selection_toolbar, |root, bar| root.child(bar))
            .when_some(block_menu_popover, |root, menu| root.child(menu))
            .when_some(collapsed_or_floating, |root, view| root.child(view))
            .into_any_element()
    }

    /// The list's trailing item: the add-block button and the note's backlinks.
    fn render_list_footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let add_bottom_btn = div()
            .id("block-add-bottom")
            .ml(px(48.))
            .mt_1()
            .px_2()
            .py_1p5()
            .rounded(px(theme::RADIUS_SM))
            .text_xs()
            .text_color(theme::ink_subtle())
            .cursor_pointer()
            .hover(|s| s.text_color(theme::ink()).bg(theme::sidebar_hover()))
            .active(|s| s.bg(theme::sidebar_active()))
            // Dropping here moves dragged blocks to the end of the note.
            .drag_over::<DragBlocks>(|style, _, _, _| {
                style
                    .border_t_2()
                    .border_color(theme::drop_target_border())
                    .bg(theme::drop_target_bg())
            })
            .on_drop(cx.listener(|this, drag: &DragBlocks, window, cx| {
                this.push_block_undo();
                let end = this.blocks.doc.blocks.len();
                if this.blocks.doc.move_blocks(&drag.ids, end) {
                    this.commit_block_document(window, cx);
                }
            }))
            .on_drop(
                cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                    this.handle_dropped_paths(paths, None, window, cx);
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.push_block_undo();
                let new_id = this
                    .blocks
                    .doc
                    .insert_block_after(None, Block::paragraph(""));
                this.focus_block(new_id, Some(0), window, cx);
                this.commit_block_document(window, cx);
            }))
            .child(t!("editor.add_block_hint"));

        let backlinks = self.render_backlinks(cx);
        div()
            .w_full()
            .px(px(self.content_pad_x))
            // The room below the note belongs to this last row, not the list's padding: the
            // list paints a focused row scrolled out of view right after its last visible row,
            // so empty padding there would show it (the title under the footer). Inside the
            // footer, that row always lands below the viewport and is clipped.
            .pb(px(96.))
            .flex()
            .flex_col()
            .child(add_bottom_btn)
            .children(backlinks)
            .into_any_element()
    }

    /// Renders one row of the virtualized block list (called only for rows near the viewport).
    fn render_list_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(block) = self.blocks.doc.blocks.get(ix).cloned() else {
            return self.render_list_footer(cx);
        };
        let plan = self.blocks.row_plans.get(ix).cloned().unwrap_or_default();
        let row = self.render_block_row(
            ix,
            &block,
            plan.list_number,
            plan.code_entry,
            plan.annotations,
            plan.compact,
            window,
            cx,
        );
        let row = self.decorate_lens_row(ix, row, cx);
        div()
            .w_full()
            .min_w_0()
            .px(px(self.content_pad_x))
            .flex()
            .flex_col()
            .child(row)
            .into_any_element()
    }

    /// Keeps the list state in step with the document: splices only the changed run of
    /// rows (so cached heights and the scroll position survive edits) and keeps the focused
    /// row rendered even when it is scrolled out of view.
    fn sync_block_list(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.blocks;
        let ids: Vec<BlockId> = state.doc.blocks.iter().map(|b| b.id).collect();
        if state.list.item_count() != state.list_ids.len() + 1 {
            state.list.reset(ids.len() + 1);
            state.list_focus = None;
        } else if state.list_ids != ids {
            let old = &state.list_ids;
            let prefix = old.iter().zip(&ids).take_while(|(a, b)| a == b).count();
            let room = old.len().min(ids.len()) - prefix;
            let suffix = old
                .iter()
                .rev()
                .zip(ids.iter().rev())
                .take(room)
                .take_while(|(a, b)| a == b)
                .count();
            state
                .list
                .splice(prefix..old.len() - suffix, ids.len() - prefix - suffix);
            // A spliced focused row lost its focus handle; re-register it below.
            if state
                .list_focus
                .and_then(|id| ids.iter().position(|b| *b == id))
                .is_some_and(|ix| ix >= prefix && ix < ids.len() - suffix)
            {
                state.list_focus = None;
            }
        }
        if state.list_focus != state.focused_block {
            if let Some(ix) = state
                .list_focus
                .and_then(|id| ids.iter().position(|b| *b == id))
            {
                state.list.splice(ix..ix + 1, 1);
            }
            if let Some(ix) = state
                .focused_block
                .and_then(|id| ids.iter().position(|b| *b == id))
            {
                let handle = state.active_input.read(cx).focus_handle(cx);
                state.list.splice_focusable(ix..ix + 1, [Some(handle)]);
            }
            state.list_focus = state.focused_block;
        }
        state.list_ids = ids;
    }

    /// Scrolls a block into view when keyboard navigation moves focus to a row that is not
    /// on screen. Rows that are at least partly visible are left alone, so clicking inside a
    /// tall block never jumps.
    pub(super) fn reveal_block(&self, id: BlockId) {
        let Some(ix) = self.blocks.doc.index_of(id) else {
            return;
        };
        let list = &self.blocks.list;
        let viewport = list.viewport_bounds();
        match list.bounds_for_item(ix) {
            Some(bounds)
                if bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom() => {}
            // Measured (near the viewport, e.g. ↑/↓ onto the next row): minimal scroll.
            Some(_) => list.scroll_to_reveal_item(ix),
            // Far rows have no measured height yet, so the minimal-scroll math can't place
            // them: jump so the row starts the viewport.
            None if ix <= list.logical_scroll_top().item_ix => list.scroll_to_reveal_item(ix),
            None => list.scroll_to(gpui::ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            }),
        }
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
        let selection = self.blocks.active_input.update(cx, |input, cx| {
            let sel = input.selected_text_range(false, window, cx)?.range;
            if sel.is_empty() {
                return None;
            }
            let bounds = input
                .bounds_for_range(sel.start..sel.end, Bounds::default(), window, cx)
                .or_else(|| {
                    input.bounds_for_range(sel.start..sel.start, Bounds::default(), window, cx)
                })?;
            Some((sel, bounds))
        });
        let Some((sel_range, sel_bounds)) = selection else {
            self.blocks.format_bar_pending.replace(None);
            return None;
        };
        if !self.format_bar_settled(block_id, sel_range, cx) {
            return None;
        }

        let mut bar = div()
            .id("inline-format-toolbar")
            .px_2()
            .py_1()
            .rounded(px(theme::RADIUS_LG))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::border_card())
            .shadow(theme::shadow_popover())
            .flex()
            .items_center()
            .gap_0p5()
            // Clicking the bar itself must not count as a new drag-selection.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.blocks.pointer_down = false;
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for (id, label, action) in [
            ("fmt-bold", "B".to_owned(), MarkAction::ToggleBold),
            ("fmt-italic", "I".to_owned(), MarkAction::ToggleItalic),
            ("fmt-underline", "U".to_owned(), MarkAction::ToggleUnderline),
            (
                "fmt-strike",
                "S".to_owned(),
                MarkAction::ToggleStrikethrough,
            ),
            ("fmt-code", "<>".to_owned(), MarkAction::ToggleCode),
            (
                "fmt-highlight",
                t!("editor.highlight"),
                MarkAction::ToggleHighlight,
            ),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_mark_to_active_selection(action.clone(), window, cx);
                    })),
            );
        }

        bar = bar.child(
            Button::new("fmt-link")
                .label(t!("editor.link"))
                .ghost()
                .xsmall()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.insert_link_or_search(window, cx);
                })),
        );

        bar = bar.child(div().w(px(1.)).h(px(14.)).bg(theme::border_subtle()).mx_1());

        for color in TextColor::ALL {
            let swatch_color = theme::block_text_color(color);
            bar = bar.child(
                div()
                    .id(("fmt-color", color as usize))
                    .size(px(20.))
                    .rounded(px(theme::RADIUS_PILL))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| {
                        s.bg(theme::sidebar_hover())
                            .border_color(theme::border_strong())
                    })
                    .active(|s| s.bg(theme::sidebar_active()))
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
            ("fmt-h1", "H1".to_owned(), BlockConversion::Heading(1)),
            ("fmt-h2", "H2".to_owned(), BlockConversion::Heading(2)),
            ("fmt-todo", t!("editor.to_do"), BlockConversion::Checklist),
            ("fmt-quote", t!("editor.quote"), BlockConversion::Quote),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_block_undo();
                        if this.blocks.doc.convert_blocks(&[block_id], conv) {
                            this.commit_block_document(window, cx);
                        }
                    })),
            );
        }

        Some(
            deferred(
                anchored()
                    .anchor(Corner::BottomLeft)
                    .offset(point(sel_bounds.origin.x, sel_bounds.origin.y - px(8.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(bar),
            )
            .with_priority(10)
            .into_any_element(),
        )
    }

    /// The format bar only appears once the selection has stopped changing for
    /// [`FORMAT_BAR_DELAY`] and the mouse is released, so it never jumps in
    /// while the user is still dragging or extending the selection.
    fn format_bar_settled(
        &self,
        block_id: BlockId,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.blocks.pointer_down {
            self.blocks.format_bar_pending.replace(None);
            return false;
        }
        let since = {
            let mut pending = self.blocks.format_bar_pending.borrow_mut();
            match &*pending {
                Some((id, r, since)) if *id == block_id && *r == range => *since,
                _ => {
                    let now = Instant::now();
                    *pending = Some((block_id, range, now));
                    now
                }
            }
        };
        let elapsed = since.elapsed();
        if elapsed >= FORMAT_BAR_DELAY {
            return true;
        }
        if !self.blocks.format_bar_wake.replace(true) {
            let wait = FORMAT_BAR_DELAY - elapsed;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.blocks.format_bar_wake.set(false);
                    cx.notify();
                });
            })
            .detach();
        }
        false
    }

    fn render_block_selection_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.blocks.selected_blocks.len();
        let label = tn!("editor.blocks_selected", count = count);

        let mut bar = div()
            .id("floating-selection-bar")
            .px_2p5()
            .py_1p5()
            .rounded(px(theme::RADIUS_LG))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::border_card())
            .shadow(theme::shadow_popover())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(theme::claude_warm())
                    .mr_1()
                    .child(label),
            );

        for (id, text, conv) in [
            ("sel-p", t!("editor.text"), BlockConversion::Paragraph),
            ("sel-h1", "H1".to_owned(), BlockConversion::Heading(1)),
            ("sel-h2", "H2".to_owned(), BlockConversion::Heading(2)),
            ("sel-ul", t!("editor.bullet"), BlockConversion::BulletedList),
            (
                "sel-ol",
                t!("editor.numbered"),
                BlockConversion::NumberedList,
            ),
            ("sel-todo", t!("editor.to_do"), BlockConversion::Checklist),
            ("sel-quote", t!("editor.quote"), BlockConversion::Quote),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(text)
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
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
            .child(div().w(px(1.)).h(px(14.)).bg(theme::border_subtle()).mx_1())
            .child(
                Button::new("sel-up")
                    .label(t!("editor.move_up"))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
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
                    .label(t!("editor.move_down"))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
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
                    .label(t!("editor.duplicate"))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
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
                    .label(t!("common.delete"))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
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
                    .label(t!("editor.done"))
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.blocks.selected_blocks.clear();
                        this.blocks.selection_anchor = None;
                        cx.notify();
                    })),
            );

        div()
            .absolute()
            .bottom(px(16.))
            .left_0()
            .right_0()
            .px_4()
            .flex()
            .justify_center()
            .child(bar)
            .into_any_element()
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
        let show_menu = self
            .blocks
            .block_menu
            .is_some_and(|menu| menu.block_id == block_id);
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
            tn!("editor.move_blocks", count = drag_ids.len()).into()
        } else {
            let preview = block.plain_text();
            let short: String = preview.chars().take(28).collect();
            if short.is_empty() {
                t!("editor.move_block").into()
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
            .pt(px(gutter_offset(&block.kind)))
            .child(
                div()
                    .id(("block-add", index))
                    .size(px(GUTTER_BUTTON))
                    .rounded(px(theme::RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(if show_controls { 0.9 } else { 0. })
                    .group_hover("block-row", |s| s.opacity(0.9))
                    .hover(|s| s.opacity(1.0).bg(theme::sidebar_hover()))
                    .active(|s| s.bg(theme::sidebar_active()))
                    .tooltip(|window, cx| {
                        Tooltip::new(t!("editor.add_block_below")).build(window, cx)
                    })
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
                            start: 0,
                        });
                        this.commit_block_document(window, cx);
                    }))
                    .child(icons::icon_sized(icons::PLUS, 12.0, theme::ink_muted())),
            )
            .child(
                div()
                    .id(("block-handle", index))
                    .size(px(GUTTER_BUTTON))
                    .rounded(px(theme::RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_grab()
                    .opacity(if show_controls { 0.9 } else { 0. })
                    .group_hover("block-row", |s| s.opacity(0.9))
                    .hover(|s| s.opacity(1.0).bg(theme::sidebar_hover()))
                    .active(|s| s.bg(theme::sidebar_active()))
                    .tooltip(|window, cx| Tooltip::new(t!("editor.drag_handle")).build(window, cx))
                    .on_drag(drag_payload, move |drag, _, _, cx| {
                        let label = drag.label.clone();
                        cx.new(move |_| DragPreview { label })
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.blocks.selection_focus);
                            let shift = event.modifiers.shift;
                            let cmd = event.modifiers.secondary();
                            if shift || cmd {
                                this.blocks.block_menu = None;
                                this.select_block_click(block_id, shift, cmd);
                            } else if this
                                .blocks
                                .block_menu
                                .is_some_and(|menu| menu.block_id == block_id)
                            {
                                this.blocks.block_menu = None;
                                this.blocks.selected_blocks.clear();
                                this.blocks.selection_anchor = None;
                            } else {
                                if !this.blocks.is_selected(block_id) {
                                    this.select_block_click(block_id, false, false);
                                }
                                this.blocks.block_menu = Some(BlockMenuState {
                                    block_id,
                                    submenu: None,
                                    anchor: point(event.position.x, event.position.y + px(14.)),
                                });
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

        div()
            .id(block_id.0)
            .group("block-row")
            .debug_selector(move || format!("block-row-{index}"))
            .w_full()
            .min_w_0()
            .when(index > 0 && !compact, |row| row.mt_1())
            .rounded(px(theme::RADIUS_MD))
            .px_1()
            .py_0p5()
            .when(is_selected, |row| row.bg(theme::block_selection_bg()))
            // Drag-select: a press on a block that is dragged onto others selects blocks.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                    this.press_block_row(block_id, event);
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, window, cx| {
                    this.drag_over_block(block_id, event, window, cx);
                }),
            )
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
            // Image files dropped on a block land right after it.
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                style.border_b_2().border_color(theme::drop_target_border())
            })
            .on_drop(
                cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                    this.handle_dropped_paths(paths, Some(block_id), window, cx);
                }),
            )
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
            .into_any_element()
    }

    pub(super) fn pill_parts(&self, row: &AnnotationRow) -> PillParts {
        // Only the result by default; clicking the pill reveals the formula behind it (the
        // tooltip shows it too). Next to its formula a result always reads "a + b = c", even
        // when the line itself already ends in "=".
        let is_inspected = self.inspected_annotation == Some(row.line);
        let show_expression = !row.is_loading && !row.expression.is_empty() && is_inspected;
        let display = super::number_format::localize(&row.display);
        let label = if row.is_section_total && !row.is_loading && !show_expression {
            format!("Σ {display}")
        } else {
            super::format_annotation_label(
                row.kind,
                &display,
                row.ends_with_equals && !show_expression,
                row.is_loading,
            )
        };
        PillParts {
            label,
            expression: show_expression.then(|| row.expression.clone().into()),
        }
    }

    /// Rendered width of the pills for `rows`, gaps included, to decide where they fit.
    fn calc_pills_width(&self, rows: &[&AnnotationRow], window: &mut Window) -> Pixels {
        let size = window.rem_size() * 0.75; // text_xs
        let measure = |text: SharedString, weight: FontWeight, window: &mut Window| {
            let mut font = gpui::font(theme::FONT_SANS);
            font.weight = weight;
            let run = gpui::TextRun {
                len: text.len(),
                font,
                color: theme::ink(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text, size, &[run], None)
                .width
        };
        let mut total = px(0.);
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                total += px(4.);
            }
            if let Some(block_id) = row.context_block {
                // Measured last frame; a typical single pill until then.
                total += self
                    .blocks
                    .context_pill_widths
                    .borrow()
                    .get(&block_id)
                    .copied()
                    .unwrap_or(px(CONTEXT_PILLS_DEFAULT_WIDTH));
                continue;
            }
            let parts = self.pill_parts(row);
            // px_2 on both sides plus the 1px border.
            total += px(18.) + measure(parts.label.into(), FontWeight::MEDIUM, window);
            if let Some(expression) = parts.expression {
                total += measure(expression, FontWeight::NORMAL, window)
                    .min(px(CALC_PILL_EXPRESSION_MAX))
                    + px(4.);
            }
        }
        total
    }

    fn render_calculation_pill(&self, row: &AnnotationRow, cx: &mut Context<Self>) -> AnyElement {
        if let Some(block_id) = row.context_block {
            return self
                .render_context_pills(block_id, cx)
                .unwrap_or_else(|| div().into_any_element());
        }
        let line = row.line;
        let PillParts { label, expression } = self.pill_parts(row);
        let tooltip = SharedString::from(row.expression.clone());
        let is_loading = row.is_loading;
        div()
            .id(("block-ann", line))
            .debug_selector(move || format!("calc-pill-{line}"))
            .flex()
            .items_center()
            .gap_1()
            .max_w_full()
            .min_w_0()
            // Shorter than a body line (24px) so a result never makes its row taller.
            .h(px(CALC_PILL_HEIGHT))
            .px_2()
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
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .hover(|s| s.border_color(theme::tint_warm_border()))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.inspected_annotation =
                            (this.inspected_annotation != Some(line)).then_some(line);
                        cx.notify();
                    }))
            })
            .when_some(expression, |pill, expression| {
                pill.child(
                    div()
                        .min_w_0()
                        .max_w(px(CALC_PILL_EXPRESSION_MAX))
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
        block_id: BlockId,
        runs: &[TextRun],
        color: Option<TextColor>,
        placeholder: &str,
        bold: bool,
        italic: bool,
        font_size: Pixels,
        line_height: Pixels,
        annotations: &[BlockAnnotation],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selection = self
            .blocks
            .pointer_drag
            .and_then(|drag| drag.text_selection(block_id));
        let mut layouts = self.blocks.text_layouts.borrow_mut();
        if annotations.is_empty() {
            let text = styled_text_for_runs(runs, color, placeholder, bold, italic, selection);
            let empty = runs.iter().all(|run| run.text.is_empty());
            layouts.insert(block_id, vec![(0, text.layout().clone(), empty)]);
            return div()
                .w_full()
                .pr(px(INPUT_RIGHT_MARGIN))
                .child(text)
                .into_any_element();
        }
        let mut line_layouts = Vec::new();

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
        let mut line_start = 0usize;
        let texts: Vec<StyledText> = lines
            .iter()
            .map(|line| {
                let len = line.iter().map(|run| run.text.len()).sum::<usize>();
                let line_selection = selection.as_ref().and_then(|sel| {
                    let start = sel.start.max(line_start);
                    let end = sel.end.min(line_start + len);
                    (start < end).then(|| start - line_start..end - line_start)
                });
                let text = styled_text_for_runs(line, color, " ", bold, italic, line_selection);
                let empty = line.is_empty();
                line_layouts.push((line_start, text.layout().clone(), empty));
                line_start += len + 1;
                text
            })
            .collect();
        layouts.insert(block_id, line_layouts);
        drop(layouts);

        // Text width from the last frame (unknown on the first one: the pill then simply
        // drops below a wrapped line until the width arrives).
        let wrap_width = self
            .blocks
            .annotated_widths
            .borrow()
            .get(&block_id)
            .map(|width| *width - px(INPUT_RIGHT_MARGIN));
        let widths = self.blocks.annotated_widths.clone();
        let editor = cx.entity().downgrade();
        let probe = gpui::canvas(
            move |bounds, _, cx| {
                let previous = widths.borrow_mut().insert(block_id, bounds.size.width);
                if previous != Some(bounds.size.width) {
                    let editor = editor.clone();
                    cx.defer(move |cx| {
                        editor.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let mut rows = Vec::with_capacity(texts.len());
        for (index, (text, line)) in texts.into_iter().zip(&lines).enumerate() {
            let line_rows: Vec<&AnnotationRow> = annotations
                .iter()
                .filter(|(local_line, _)| *local_line == index)
                .map(|(_, row)| row)
                .collect();
            if line_rows.is_empty() {
                rows.push(div().w_full().child(text).into_any_element());
                continue;
            }
            let mut pills = || {
                line_rows
                    .iter()
                    .map(|row| self.render_calculation_pill(row, cx))
                    .collect::<Vec<_>>()
            };
            let natural = natural_line_width(line, font_size, bold, italic, window);
            let room = self.calc_pills_width(&line_rows, window) + px(CALC_PILL_GAP);
            // A wrapped line whose last visual line still has room: the pill follows that
            // last character, like it does on a single line.
            let wrapped_end = wrap_width
                .filter(|width| natural > *width)
                .and_then(|width| {
                    wrapped_line_end(line, font_size, line_height, bold, italic, width, window)
                        .filter(|end| end.x + room <= width)
                });
            if let Some(end) = wrapped_end {
                rows.push(
                    div()
                        .w_full()
                        .relative()
                        .child(text)
                        .child(
                            div()
                                .absolute()
                                .left(end.x + px(CALC_PILL_GAP))
                                .top(end.y)
                                .h(line_height)
                                .flex()
                                .items_center()
                                .gap_1()
                                .children(pills()),
                        )
                        .into_any_element(),
                );
                continue;
            }
            // Otherwise a wrapping row: the text grows up to its natural width (so the pill
            // sits right after it) and shrinks to the row when longer, wrapping inside; the
            // pill drops below when it no longer fits. Growing gives the text a definite
            // width — a shrink-only text item can be laid out at ~0px, one glyph per line.
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(CALC_PILL_GAP))
                    .child(
                        div()
                            .flex_auto()
                            .min_w_0()
                            .max_w(natural + px(NATURAL_WIDTH_SLACK))
                            .child(text),
                    )
                    .children(pills())
                    .into_any_element(),
            );
        }
        div()
            .w_full()
            .relative()
            .pr(px(INPUT_RIGHT_MARGIN))
            .flex()
            .flex_col()
            .child(probe)
            .children(rows)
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
        if is_focused {
            let placeholder = placeholder_for(&block.kind);
            // Re-applied when the language changes too, since the text is translated here.
            let shown = (placeholder, notes_i18n::language());
            if self.blocks.input_placeholder != Some(shown) {
                self.blocks.input_placeholder = Some(shown);
                self.blocks.active_input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder.text(), window, cx);
                });
            }
        }
        let indent_px = px(block.indent() as f32 * 22.0);
        let text_color = block.color.map_or_else(theme::ink, theme::block_text_color);

        match &block.kind {
            BlockKind::Paragraph { runs } => div()
                .w_full()
                .min_h(px(theme::LINE_HEIGHT_BODY))
                .py_1()
                .child(if is_focused {
                    self.render_active_text_input(
                        px(theme::TEXT_BODY),
                        px(theme::LINE_HEIGHT_BODY),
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
                        .min_h(px(theme::LINE_HEIGHT_BODY))
                        .text_size(px(theme::TEXT_BODY))
                        .line_height(px(theme::LINE_HEIGHT_BODY))
                        .text_color(text_color)
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                this.press_block_text(block_id, event);
                            }),
                        )
                        .on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                this.click_block_text(block_id, event, window, cx);
                            }),
                        )
                        .child(self.render_annotated_runs(
                            block_id,
                            runs,
                            block.color,
                            " ",
                            false,
                            false,
                            px(theme::TEXT_BODY),
                            px(theme::LINE_HEIGHT_BODY),
                            annotations,
                            window,
                            cx,
                        ))
                        .into_any_element()
                })
                .into_any_element(),
            BlockKind::Heading { level, runs } => {
                let (size, lh) = match level {
                    1 => (px(theme::TEXT_H1), px(theme::TEXT_H1 * 1.25)),
                    2 => (px(theme::TEXT_H2), px(theme::TEXT_H2 * 1.3)),
                    _ => (px(theme::TEXT_H3), px(theme::TEXT_H3 * 1.35)),
                };
                div()
                    .w_full()
                    // Notion-like rhythm: more air above larger headings.
                    .pt(match level {
                        1 => px(22.0),
                        2 => px(16.0),
                        _ => px(10.0),
                    })
                    .pb(px(2.0))
                    .child(if is_focused {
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
                            .min_h(lh)
                            .text_size(size)
                            .line_height(lh)
                            .font_weight(FontWeight::BOLD)
                            .text_color(text_color)
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                    this.press_block_text(block_id, event);
                                }),
                            )
                            .on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    this.click_block_text(block_id, event, window, cx);
                                },
                            ))
                            .child(self.render_annotated_runs(
                                block_id,
                                runs,
                                block.color,
                                &match level {
                                    1 => t!("editor.heading_1"),
                                    2 => t!("editor.heading_2"),
                                    _ => t!("editor.heading_3"),
                                },
                                true,
                                false,
                                size,
                                lh,
                                annotations,
                                window,
                                cx,
                            ))
                            .into_any_element()
                    })
                    .into_any_element()
            }
            BlockKind::BulletedList { runs, indent } => {
                let bullet = bullet_for_depth(*indent);
                let body = if is_focused {
                    self.render_active_text_input(
                        px(theme::TEXT_BODY),
                        px(theme::LINE_HEIGHT_BODY),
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
                        .min_h(px(theme::LINE_HEIGHT_BODY))
                        .whitespace_normal()
                        .text_size(px(theme::TEXT_BODY))
                        .line_height(px(theme::LINE_HEIGHT_BODY))
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                this.press_block_text(block_id, event);
                            }),
                        )
                        .on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                this.click_block_text(block_id, event, window, cx);
                            }),
                        )
                        .child(self.render_annotated_runs(
                            block_id,
                            runs,
                            block.color,
                            " ",
                            false,
                            false,
                            px(theme::TEXT_BODY),
                            px(theme::LINE_HEIGHT_BODY),
                            annotations,
                            window,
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
                            .line_height(px(theme::LINE_HEIGHT_BODY))
                            .text_size(px(theme::TEXT_BODY))
                            .text_color(theme::ink_muted())
                            .child(bullet),
                    )
                    .child(div().flex_1().min_w_0().max_w_full().child(body))
                    .into_any_element()
            }
            BlockKind::NumberedList { runs, indent } => {
                let marker = list_marker(list_number, *indent);
                let body = if is_focused {
                    self.render_active_text_input(
                        px(theme::TEXT_BODY),
                        px(theme::LINE_HEIGHT_BODY),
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
                        .min_h(px(theme::LINE_HEIGHT_BODY))
                        .whitespace_normal()
                        .text_size(px(theme::TEXT_BODY))
                        .line_height(px(theme::LINE_HEIGHT_BODY))
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                this.press_block_text(block_id, event);
                            }),
                        )
                        .on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                this.click_block_text(block_id, event, window, cx);
                            }),
                        )
                        .child(self.render_annotated_runs(
                            block_id,
                            runs,
                            block.color,
                            " ",
                            false,
                            false,
                            px(theme::TEXT_BODY),
                            px(theme::LINE_HEIGHT_BODY),
                            annotations,
                            window,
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
                            .line_height(px(theme::LINE_HEIGHT_BODY))
                            .text_size(px(14.0))
                            .text_color(theme::ink_muted())
                            .child(marker),
                    )
                    .child(div().flex_1().min_w_0().max_w_full().child(body))
                    .into_any_element()
            }
            BlockKind::Checklist { checked, runs, .. } => {
                let is_checked = *checked;
                // Done to-dos are struck through and dimmed (Notion, Obsidian).
                let struck: Vec<TextRun>;
                let runs = if is_checked {
                    struck = runs
                        .iter()
                        .map(|run| {
                            let mut run = run.clone();
                            run.marks.strikethrough = true;
                            run
                        })
                        .collect();
                    &struck
                } else {
                    runs
                };
                let body = if is_focused {
                    self.render_active_text_input(
                        px(theme::TEXT_BODY),
                        px(theme::LINE_HEIGHT_BODY),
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
                        .min_h(px(theme::LINE_HEIGHT_BODY))
                        .whitespace_normal()
                        .text_size(px(theme::TEXT_BODY))
                        .line_height(px(theme::LINE_HEIGHT_BODY))
                        .when(is_checked, |d| d.opacity(0.55))
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                this.press_block_text(block_id, event);
                            }),
                        )
                        .on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                this.click_block_text(block_id, event, window, cx);
                            }),
                        )
                        .child(self.render_annotated_runs(
                            block_id,
                            runs,
                            block.color,
                            " ",
                            false,
                            false,
                            px(theme::TEXT_BODY),
                            px(theme::LINE_HEIGHT_BODY),
                            annotations,
                            window,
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
                            .rounded(px(theme::RADIUS_SM))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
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
                let body = div()
                    .w_full()
                    .min_h(px(theme::LINE_HEIGHT_BODY))
                    .py_0p5()
                    .child(if is_focused {
                        self.render_active_text_input(
                            px(theme::TEXT_BODY),
                            px(theme::LINE_HEIGHT_BODY),
                            false,
                            false,
                            theme::ink_secondary(),
                            annotations,
                            window,
                            cx,
                        )
                    } else {
                        div()
                            .id(("blk-quote", index))
                            .w_full()
                            .min_h(px(theme::LINE_HEIGHT_BODY))
                            .text_size(px(theme::TEXT_BODY))
                            .line_height(px(theme::LINE_HEIGHT_BODY))
                            .text_color(theme::ink_secondary())
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                    this.press_block_text(block_id, event);
                                }),
                            )
                            .on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    this.click_block_text(block_id, event, window, cx);
                                },
                            ))
                            .child(self.render_annotated_runs(
                                block_id,
                                runs,
                                block.color,
                                " ",
                                false,
                                false,
                                px(theme::TEXT_BODY),
                                px(theme::LINE_HEIGHT_BODY),
                                annotations,
                                window,
                                cx,
                            ))
                            .into_any_element()
                    });
                div()
                    .pl_3()
                    .py_0p5()
                    .border_l_3()
                    .border_color(theme::claude_warm())
                    .child(body)
                    .into_any_element()
            }
            BlockKind::Callout { callout, runs } => {
                let body = div()
                    .w_full()
                    .min_h(px(theme::LINE_HEIGHT_BODY))
                    .py_0p5()
                    .child(if is_focused {
                        self.render_active_text_input(
                            px(theme::TEXT_BODY),
                            px(theme::LINE_HEIGHT_BODY),
                            false,
                            false,
                            text_color,
                            annotations,
                            window,
                            cx,
                        )
                    } else {
                        div()
                            .id(("blk-callout", index))
                            .w_full()
                            .min_h(px(theme::LINE_HEIGHT_BODY))
                            .text_size(px(theme::TEXT_BODY))
                            .line_height(px(theme::LINE_HEIGHT_BODY))
                            .text_color(text_color)
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                    this.press_block_text(block_id, event);
                                }),
                            )
                            .on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    this.click_block_text(block_id, event, window, cx);
                                },
                            ))
                            .child(self.render_annotated_runs(
                                block_id,
                                runs,
                                block.color,
                                " ",
                                false,
                                false,
                                px(theme::TEXT_BODY),
                                px(theme::LINE_HEIGHT_BODY),
                                annotations,
                                window,
                                cx,
                            ))
                            .into_any_element()
                    });
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(px(theme::RADIUS_MD))
                    .bg(theme::surface_subtle())
                    .border_1()
                    .border_color(theme::border_subtle())
                    .child(
                        div()
                            .flex_none()
                            .h(px(theme::LINE_HEIGHT_BODY))
                            .flex()
                            .items_center()
                            .text_size(px(theme::TEXT_BODY))
                            .child(callout_icon(callout)),
                    )
                    .child(div().flex_1().min_w_0().child(body))
                    .into_any_element()
            }
            BlockKind::Code { language, code } => {
                let lang_label = if language.trim().is_empty() {
                    t!("editor.code_language_default")
                } else {
                    language.clone()
                };
                let offer_language = code_entry.is_none()
                    && !matches!(
                        language.split_whitespace().next(),
                        Some("js" | "javascript" | "sh" | "bash")
                    );
                let run_hint = if offer_language {
                    Some(t!("editor.choose_language"))
                } else if code_entry.is_none() {
                    Some(t!("editor.no_runnable_source"))
                } else {
                    None
                };
                let note_id = self.state.note.as_ref().map(|note| note.id);
                let run_btn = code_entry.as_ref().map(|(ci, cb)| {
                    let ci = *ci;
                    let cb = cb.clone();
                    Button::new(("blk-run", index))
                        .label(t!("editor.run"))
                        .ghost()
                        .xsmall()
                        .cursor_pointer()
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
                                    this.code_output.insert(
                                        ci,
                                        (false, super::error_text::localize(&*err).into()),
                                    );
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
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child({
                                        let code = code.clone();
                                        Button::new(("blk-copy", index))
                                            .label(t!("common.copy"))
                                            .ghost()
                                            .xsmall()
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(code.clone()),
                                                );
                                                this.status.set_info(t!("editor.code_copied"));
                                                cx.notify();
                                            }))
                                    })
                                    .when_some(run_btn, |hdr, btn| hdr.child(btn)),
                            ),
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
                                                .cursor_pointer()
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
                                px(theme::TEXT_CODE),
                                px(theme::TEXT_CODE * 1.5),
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
                            .min_h(px(20.))
                            .font_family(SharedString::from(theme::FONT_MONO))
                            .text_size(px(theme::TEXT_CODE))
                            .line_height(px(theme::TEXT_CODE * 1.5))
                            .text_color(theme::ink())
                            .cursor_text()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_block(block_id, None, window, cx);
                            }))
                            .child(if code.is_empty() {
                                t!("editor.write_code")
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
                .px_1()
                .rounded(px(theme::RADIUS_SM))
                .cursor_pointer()
                .hover(|s| s.bg(theme::sidebar_hover()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.enter_block_selection(vec![block_id], window, cx);
                }))
                .child(div().w_full().h(px(1.)).bg(theme::border_strong()))
                .into_any_element(),
            BlockKind::Table { headers, rows } => {
                self.render_table_block(index, block_id, headers, rows, cx)
            }
            BlockKind::View { view_id, ephemeral } => {
                self.render_view_block(index, block_id, *view_id, *ephemeral, window, cx)
            }
            BlockKind::Image {
                asset,
                alt,
                width_pct,
                ..
            } => self.render_image_block(index, block_id, asset, alt, *width_pct, cx),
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
        let positions: Vec<(Bounds<Pixels>, &AnnotationRow, bool)> = if annotations.is_empty() {
            Vec::new()
        } else {
            self.blocks.active_input.update(cx, |input, cx| {
                let text = input.value();
                let last_line = text.matches('\n').count();
                annotations
                    .iter()
                    .filter_map(|(line, row)| {
                        let byte = line_end_offset(text.as_ref(), *line)?;
                        let utf16 = input.text().offset_to_offset_utf16(byte);
                        let bounds =
                            input.bounds_for_range(utf16..utf16, Bounds::default(), window, cx)?;
                        (bounds.origin.x > px(0.) && bounds.origin.y >= px(0.)).then_some((
                            bounds,
                            row,
                            *line == last_line,
                        ))
                    })
                    .collect()
            })
        };
        // Same rule as unfocused text: the pill follows the line's last character while it
        // fits; on the block's last line it otherwise drops below instead of being clipped.
        let wrap_width = self.blocks.active_input_width.get() - px(INPUT_RIGHT_MARGIN);
        let placements: Vec<(Point<Pixels>, Pixels, &AnnotationRow)> = positions
            .into_iter()
            .map(|(bounds, row, is_last_line)| {
                let room = self.calc_pills_width(&[row], window) + px(CALC_PILL_GAP);
                let fits = wrap_width <= px(0.) || bounds.origin.x + room <= wrap_width;
                if fits || !is_last_line {
                    let at = point(bounds.origin.x + px(CALC_PILL_GAP), bounds.origin.y);
                    (at, bounds.size.height, row)
                } else {
                    let at = point(px(0.), bounds.origin.y + bounds.size.height);
                    (at, px(CALC_PILL_HEIGHT), row)
                }
            })
            .collect();
        let pill_below = placements.iter().any(|(at, _, _)| at.x == px(0.));
        let floating_format_bar = self.render_inline_format_toolbar(window, cx);
        let caret_menu = self
            .render_slash_menu(cx)
            .map(|menu| (menu, SLASH_MENU_MAX_HEIGHT))
            .or_else(|| {
                let count = self.links.as_ref().map_or(0, Vec::len) as f32;
                self.render_block_mention_popover(cx)
                    .map(|menu| (menu, 8.0 + count * 32.0))
            })
            .and_then(|(menu, height)| self.caret_popover(menu, height, window, cx));
        let settle = self.blocks.active_input_settle.clone();
        if settle.get() > 0 {
            settle.set(settle.get() - 1);
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let origin = self.blocks.active_input_origin.clone();
        let width = self.blocks.active_input_width.clone();
        let editor = cx.entity().downgrade();
        div()
            .w_full()
            .relative()
            .when(pill_below, |input| input.pb(px(CALC_PILL_HEIGHT)))
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        origin.set(bounds.origin);
                        if width.replace(bounds.size.width) != bounds.size.width {
                            settle.set(3);
                            let editor = editor.clone();
                            cx.defer(move |cx| {
                                editor.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.blocks.pointer_down = true;
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| {
                if std::mem::take(&mut this.blocks.pointer_down) {
                    cx.notify();
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.blocks.pointer_down) {
                        cx.notify();
                    }
                }),
            )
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
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                this.handle_block_move_up(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                this.handle_block_move_down(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                this.handle_block_move_left(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                this.handle_block_move_right(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                // Lists nest; other text blocks swallow Tab so no literal spaces end up in the
                // Markdown (Obsidian would read them as an indented code block). Code keeps Tab.
                if this.try_indent_focused_list(1, window, cx) || !this.focused_block_is_code() {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &OutdentInline, window, cx| {
                if this.try_indent_focused_list(-1, window, cx) || !this.focused_block_is_code() {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .key_context("BlockInput")
            .on_action(
                cx.listener(|this, _: &super::actions::BlockSelectUp, window, cx| {
                    this.block_select_vertical(-1, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &super::actions::BlockSelectDown, window, cx| {
                    this.block_select_vertical(1, window, cx);
                }),
            )
            .capture_action(cx.listener(|this, _: &SelectToStart, window, cx| {
                // Cmd+Shift+Up moves the block (Notion); gpui-component binds it to a selection.
                if this.move_focused_blocks(-1, window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &SelectToEnd, window, cx| {
                if this.move_focused_blocks(1, window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &SelectAll, window, cx| {
                // Second Cmd+A (text already fully selected) selects every block.
                let all_selected = this.blocks.active_input.update(cx, |input, cx| {
                    let len = input.text().offset_to_offset_utf16(input.text().len());
                    len == 0
                        || input
                            .selected_text_range(false, window, cx)
                            .is_some_and(|sel| sel.range.start == 0 && sel.range.end >= len)
                });
                if all_selected {
                    window.prevent_default();
                    cx.stop_propagation();
                    let all = this
                        .blocks
                        .doc
                        .blocks
                        .iter()
                        .map(|block| block.id)
                        .collect();
                    this.enter_block_selection(all, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Delete, window, cx| {
                this.handle_block_forward_delete(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.handle_block_escape(window, cx);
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
            .when_some(floating_format_bar, |container, bar| container.child(bar))
            .when_some(caret_menu, |container, menu| container.child(menu))
            .children(placements.into_iter().map(|(at, height, row)| {
                div()
                    .absolute()
                    .left(at.x)
                    .right_0()
                    .top(at.y)
                    .h(height)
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
                    .when(!is_editing, |cell| {
                        cell.hover(|s| s.bg(theme::sidebar_hover()))
                    })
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
                            input.set_placeholder(t!("editor.placeholder.cell_value"), window, cx);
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
                        .when(!is_editing, |cell| {
                            cell.hover(|s| s.bg(theme::sidebar_hover()))
                        })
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
                                input.set_placeholder(
                                    t!("editor.placeholder.cell_value"),
                                    window,
                                    cx,
                                );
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
                            .label(t!("editor.add_row"))
                            .ghost()
                            .xsmall()
                            .cursor_pointer()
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
                            .label(t!("editor.add_column"))
                            .ghost()
                            .xsmall()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.push_block_undo();
                                if let Some(block) = this.blocks.doc.get_mut(block_id)
                                    && let BlockKind::Table { headers, rows } = &mut block.kind
                                {
                                    headers.push(t!(
                                        "editor.column_header",
                                        number = headers.len() + 1
                                    ));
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
                            .child(t!("editor.ephemeral_view")),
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
                .hover(|s| {
                    s.border_color(theme::claude_warm())
                        .bg(theme::sidebar_hover())
                })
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
                        .child(t!("editor.expand_live_view")),
                )
                .into_any_element();
        }

        div().into_any_element()
    }

    fn render_block_action_menu(&self, menu: BlockMenuState, cx: &mut Context<Self>) -> AnyElement {
        let block_id = menu.block_id;
        let targets =
            if self.blocks.is_selected(block_id) && !self.blocks.selected_blocks.is_empty() {
                self.blocks.ordered_selection()
            } else {
                vec![block_id]
            };
        let count = targets.len();

        let first = self.blocks.doc.get(targets[0]);
        let current_kind = first.and_then(|b| block_conversion_of(&b.kind));
        let uniform_kind = targets.iter().all(|id| {
            self.blocks
                .doc
                .get(*id)
                .and_then(|b| block_conversion_of(&b.kind))
                == current_kind
        });
        let current_kind = current_kind.filter(|_| uniform_kind);
        let current_color = first
            .and_then(|b| b.color)
            .filter(|_| {
                targets
                    .iter()
                    .all(|id| self.blocks.doc.get(*id).map(|b| b.color) == first.map(|b| b.color))
            })
            .unwrap_or(TextColor::Default);
        let kind_label = current_kind
            .filter(|kind| TURN_INTO_OPTIONS.contains(kind))
            .map(turn_into_label);
        let header = if count > 1 {
            tn!("editor.blocks_count", count = count)
        } else {
            kind_label.unwrap_or_else(|| t!("editor.block"))
        };

        let open_submenu = |submenu: Option<BlockSubmenu>| {
            cx.listener(move |this: &mut Self, hovered: &bool, _, cx| {
                if *hovered
                    && let Some(menu) = this.blocks.block_menu.as_mut()
                    && menu.submenu != submenu
                {
                    menu.submenu = submenu;
                    cx.notify();
                }
            })
        };
        let toggle_submenu = |submenu: BlockSubmenu| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                if let Some(menu) = this.blocks.block_menu.as_mut() {
                    menu.submenu = (menu.submenu != Some(submenu)).then_some(submenu);
                    cx.notify();
                }
            })
        };
        let chevron = |hint: Option<AnyElement>| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(hint)
                .child(icons::icon_sized(
                    icons::CHEVRON_RIGHT,
                    12.,
                    theme::ink_subtle(),
                ))
                .into_any_element()
        };

        let targets_up = targets.clone();
        let targets_down = targets.clone();
        let targets_dup = targets.clone();
        let targets_del = targets.clone();

        let move_button = |id: &'static str, icon: &'static str, tip: SharedString| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme::RADIUS_MD))
                .cursor_pointer()
                .hover(|s| s.bg(theme::sidebar_active()))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(icons::icon_sized(icon, 13., theme::ink_muted()))
        };

        let main = div()
            .w(px(224.))
            .p_1()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_LG))
            .bg(theme::surface_elevated())
            .border_1()
            .border_color(theme::border_card())
            .shadow(theme::shadow_popover())
            .child(
                div()
                    .px_2()
                    .pt_1()
                    .pb_1()
                    .text_xs()
                    .font_medium()
                    .text_color(if count > 1 {
                        theme::claude_warm()
                    } else {
                        theme::ink_muted()
                    })
                    .child(header),
            )
            .child(
                menu_row(
                    "bm-turn-into",
                    Some(icons::PENCIL),
                    t!("editor.turn_into"),
                    Some(chevron(None)),
                    false,
                    menu.submenu == Some(BlockSubmenu::TurnInto),
                )
                .on_hover(open_submenu(Some(BlockSubmenu::TurnInto)))
                .on_click(toggle_submenu(BlockSubmenu::TurnInto)),
            )
            .child(
                menu_row(
                    "bm-color",
                    None,
                    t!("editor.color"),
                    Some(chevron(Some(
                        div()
                            .size(px(10.))
                            .rounded_full()
                            .bg(theme::block_text_color(current_color))
                            .into_any_element(),
                    ))),
                    false,
                    menu.submenu == Some(BlockSubmenu::Color),
                )
                .on_hover(open_submenu(Some(BlockSubmenu::Color)))
                .on_click(toggle_submenu(BlockSubmenu::Color)),
            )
            .child(menu_separator())
            .child(
                menu_row(
                    "bm-dup",
                    Some(icons::COPY),
                    t!("editor.duplicate"),
                    Some(menu_hint("⌘D")),
                    false,
                    false,
                )
                .on_hover(open_submenu(None))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.push_block_undo();
                    let next = this.blocks.doc.duplicate_blocks(&targets_dup);
                    this.blocks.block_menu = None;
                    if !next.is_empty() {
                        this.blocks.selected_blocks = next;
                    }
                    this.commit_block_document(window, cx);
                })),
            )
            .child(
                menu_row(
                    "bm-move",
                    Some(icons::GRIP_VERTICAL),
                    t!("editor.move"),
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                move_button(
                                    "bm-up",
                                    icons::ARROW_UP,
                                    t!("editor.move_up_shortcut").into(),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.push_block_undo();
                                        if this.blocks.doc.move_blocks_by(&targets_up, -1) {
                                            // Keep the menu open so moves can be repeated.
                                            this.commit_block_document(window, cx);
                                        }
                                    },
                                )),
                            )
                            .child(
                                move_button(
                                    "bm-down",
                                    icons::ARROW_DOWN,
                                    t!("editor.move_down_shortcut").into(),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.push_block_undo();
                                        if this.blocks.doc.move_blocks_by(&targets_down, 1) {
                                            this.commit_block_document(window, cx);
                                        }
                                    },
                                )),
                            )
                            .into_any_element(),
                    ),
                    false,
                    false,
                )
                .cursor_default()
                .on_hover(open_submenu(None)),
            )
            .child(menu_separator())
            .child(
                menu_row(
                    "bm-del",
                    Some(icons::TRASH),
                    t!("common.delete"),
                    Some(menu_hint("⌫")),
                    true,
                    false,
                )
                .on_hover(open_submenu(None))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.push_block_undo();
                    this.blocks.doc.remove_blocks(&targets_del);
                    this.blocks.block_menu = None;
                    this.blocks.selected_blocks.clear();
                    this.blocks.selection_anchor = None;
                    this.sync_focused_block_input(window, cx);
                    this.commit_block_document(window, cx);
                })),
            );

        let submenu = menu.submenu.map(|submenu| {
            let mut panel = div()
                .w(px(184.))
                .p_1()
                .flex()
                .flex_col()
                .rounded(px(theme::RADIUS_LG))
                .bg(theme::surface_elevated())
                .border_1()
                .border_color(theme::border_card())
                .shadow(theme::shadow_popover());
            let check = || icons::icon_sized(icons::CHECK, 12., theme::accent()).into_any_element();
            match submenu {
                BlockSubmenu::TurnInto => {
                    for (index, conv) in TURN_INTO_OPTIONS.into_iter().enumerate() {
                        let targets = targets.clone();
                        let selected = current_kind == Some(conv);
                        panel = panel.child(
                            menu_row(
                                ("bm-conv", index),
                                None,
                                turn_into_label(conv),
                                selected.then(check),
                                false,
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.push_block_undo();
                                    this.blocks.block_menu = None;
                                    if this.blocks.doc.convert_blocks(&targets, conv) {
                                        this.commit_block_document(window, cx);
                                    } else {
                                        cx.notify();
                                    }
                                },
                            )),
                        );
                    }
                }
                BlockSubmenu::Color => {
                    for color in TextColor::ALL {
                        let targets = targets.clone();
                        let selected = current_color == color;
                        panel = panel.child(
                            menu_row(
                                ("bm-color-opt", color as usize),
                                None,
                                color_label(color),
                                selected.then(check),
                                false,
                                false,
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(12.))
                                    .size(px(10.))
                                    .rounded_full()
                                    .bg(theme::block_text_color(color)),
                            )
                            .relative()
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.push_block_undo();
                                    this.blocks.block_menu = None;
                                    let target = (color != TextColor::Default).then_some(color);
                                    if this.blocks.doc.set_blocks_color(&targets, target) {
                                        this.commit_block_document(window, cx);
                                    } else {
                                        cx.notify();
                                    }
                                },
                            )),
                        );
                    }
                }
            }
            panel
        });

        let bar = div()
            .id("floating-block-action-menu")
            .flex()
            .items_start()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(main)
            .children(submenu);

        deferred(
            div()
                .id("block-action-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.blocks.block_menu = None;
                        if this.blocks.selected_blocks.len() <= 1 {
                            this.blocks.selected_blocks.clear();
                            this.blocks.selection_anchor = None;
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.blocks.block_menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    anchored()
                        .position(menu.anchor)
                        .snap_to_window_with_margin(px(12.))
                        .child(bar),
                ),
        )
        .with_priority(10)
        .into_any_element()
    }

    /// Places a popover under the caret, or above it when it would not fit below (Notion).
    fn caret_popover(
        &self,
        menu: AnyElement,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let caret = self.blocks.active_input.update(cx, |input, cx| {
            let at = input.text().offset_to_offset_utf16(input.cursor());
            input.bounds_for_range(at..at, Bounds::default(), window, cx)
        })?;
        let origin = self.blocks.active_input_origin.get();
        let top = origin.y + caret.origin.y;
        let bottom = origin.y + caret.bottom();
        let fits_below = bottom + px(height + 12.) <= window.viewport_size().height;
        let (corner, y) = if fits_below {
            (Corner::TopLeft, bottom + px(4.))
        } else {
            (Corner::BottomLeft, top - px(4.))
        };
        Some(
            deferred(
                anchored()
                    .anchor(corner)
                    .position(point(origin.x + caret.origin.x, y))
                    .snap_to_window_with_margin(px(8.))
                    .child(menu),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }

    fn render_slash_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.blocks.slash_menu.as_ref()?;
        let commands = menu.filtered();
        if commands.is_empty() {
            return None;
        }
        let selected = menu.selected.min(commands.len() - 1);
        // Child 0 is the header row.
        self.blocks.slash_scroll.scroll_to_item(selected + 1);

        Some(
            div()
                .id("slash-menu")
                .w(px(264.0))
                .max_h(px(SLASH_MENU_MAX_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&self.blocks.slash_scroll)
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
                        .child(t!("editor.insert_or_turn_into")),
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
                                .child(cmd.label()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::ink_muted())
                                .child(cmd.hint()),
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

/// Size of the gutter's add/drag buttons.
const GUTTER_BUTTON: f32 = 20.0;

/// Top padding that centers the gutter buttons on the block's first line of text, so they line
/// up with single-line blocks. Mirrors the top padding and line height in `render_block_body`.
fn gutter_offset(kind: &BlockKind) -> f32 {
    let (top, line_height) = match kind {
        BlockKind::Paragraph { .. } => (4.0, theme::LINE_HEIGHT_BODY),
        BlockKind::Heading { level, .. } => match level {
            1 => (22.0, theme::TEXT_H1 * 1.25),
            2 => (16.0, theme::TEXT_H2 * 1.3),
            _ => (10.0, theme::TEXT_H3 * 1.35),
        },
        // Outer `py_0p5` plus the body's `py_0p5`.
        BlockKind::Quote { .. } => (4.0, theme::LINE_HEIGHT_BODY),
        // 1px border, `py_2`, and the body's `py_0p5`.
        BlockKind::Callout { .. } => (11.0, theme::LINE_HEIGHT_BODY),
        _ => (0.0, theme::LINE_HEIGHT_BODY),
    };
    (top + (line_height - GUTTER_BUTTON) / 2.0).max(0.0)
}

/// Horizontal padding of the writing surface for a pane `width` wide: ~4% of the width,
/// never tighter than the block gutter needs nor looser than a comfortable margin.
pub(super) fn content_pad_x(width: Pixels) -> f32 {
    (f32::from(width) * 0.04).clamp(EDITOR_PAD_X - 6.0, 56.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_background_splits_styles_and_fills_gaps() {
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let bg = gpui::red();
        let out = overlay_background(vec![(2..6, bold), (8..10, bold)], 4..9, bg);
        let spans: Vec<_> = out
            .iter()
            .map(|(range, style)| {
                (
                    range.clone(),
                    style.font_weight.is_some(),
                    style.background_color.is_some(),
                )
            })
            .collect();
        assert_eq!(
            spans,
            [
                (2..4, true, false),
                (4..6, true, true),
                (6..8, false, true),
                (8..9, true, true),
                (9..10, true, false),
            ]
        );
        // No styles at all: the selection is one plain highlighted span.
        let out = overlay_background(Vec::new(), 1..3, bg);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 1..3);
    }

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
        assert_eq!(
            paste_markdown_blocks(&mut doc, id, 2..6, "plain text", &mut history),
            None
        );
        assert_eq!(
            paste_markdown_blocks(&mut doc, code.id, 0..0, "# Literal", &mut history),
            None
        );
        assert_eq!(doc, before);
        assert!(!history.can_undo());

        paste_markdown_blocks(&mut doc, id, 2..6, "- [x] Done", &mut history).unwrap();
        assert_eq!(doc.blocks[0].id, id);
        assert_eq!(doc.blocks[3], code);
        assert!(matches!(
            doc.blocks[1].kind,
            BlockKind::Checklist { checked: true, .. }
        ));
        assert_eq!(doc.blocks[0].plain_text(), "á");
        assert_eq!(doc.blocks[2].plain_text(), "é");
        assert!(doc.blocks[0].runs().unwrap()[0].marks.bold);
        assert!(doc.blocks[2].runs().unwrap()[0].marks.italic);
        assert_eq!(history.undo(doc), Some(before));
    }

    #[test]
    fn list_markers_change_with_depth_like_notion() {
        assert_eq!(list_marker(3, 0), "3.");
        assert_eq!(list_marker(1, 1), "a.");
        assert_eq!(list_marker(27, 1), "aa.");
        assert_eq!(list_marker(4, 2), "iv.");
        assert_eq!(list_marker(2, 3), "2.");
        assert_eq!(bullet_for_depth(0), "•");
        assert_eq!(bullet_for_depth(1), "◦");
        assert_eq!(bullet_for_depth(4), "◦");
        assert_eq!(
            placeholder_for(&BlockKind::Heading {
                level: 2,
                runs: Vec::new()
            }),
            Placeholder::Heading2
        );
    }

    #[test]
    fn slash_opens_at_block_start_or_after_a_space_only() {
        assert_eq!(slash_query("/h1", 3), Some((0, "h1")));
        assert_eq!(slash_query("hello /to", 9), Some((6, "to")));
        assert_eq!(slash_query("and/or", 6), None);
        assert_eq!(slash_query("see https://x", 13), None);
        assert_eq!(slash_query("/ x", 3), None);
        assert_eq!(
            slash_query("/head", 3),
            Some((0, "he")),
            "caret bounds the query"
        );
    }

    #[test]
    fn slash_ranking_prefers_prefixes_and_knows_aliases() {
        let menu = |query: &str| SlashMenuState {
            block_id: BlockId::new(),
            query: query.into(),
            selected: 0,
            start: 0,
        };
        assert_eq!(menu("t").filtered()[0].id, "text");
        assert_eq!(menu("ta").filtered()[0].id, "table");
        assert_eq!(menu("checkbox").filtered()[0].id, "todo");
        assert_eq!(menu("hr").filtered()[0].id, "divider");
        assert_eq!(menu("ul").filtered()[0].id, "bullet");
    }

    #[test]
    fn plain_multiline_paste_becomes_one_block_per_line() {
        let mut doc = BlockDocument::from_markdown("- before after");
        let id = doc.blocks[0].id;
        let mut history = DocumentHistory::default();
        let (focus, cursor) =
            paste_markdown_blocks(&mut doc, id, 7..7, "one\ntwo\nthree ", &mut history).unwrap();
        let texts: Vec<_> = doc.blocks.iter().map(Block::plain_text).collect();
        assert_eq!(texts, ["before one", "two", "three after"]);
        assert!(
            doc.blocks
                .iter()
                .all(|b| matches!(b.kind, BlockKind::BulletedList { .. }))
        );
        assert_eq!(focus, doc.blocks[2].id);
        assert_eq!(cursor, "three ".len());
        assert!(history.can_undo());

        // A single formatted line pastes inline with its marks.
        let mut doc = BlockDocument::from_markdown("ab");
        let id = doc.blocks[0].id;
        let (_, cursor) = paste_markdown_blocks(&mut doc, id, 1..1, "**x**", &mut history).unwrap();
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(doc.blocks[0].plain_text(), "axb");
        assert!(doc.blocks[0].runs().unwrap()[1].marks.bold);
        assert_eq!(cursor, 2);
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
            start: 0,
        };
        let results = menu.filtered();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "todo");

        let view_menu = SlashMenuState {
            block_id: BlockId::new(),
            query: "live".into(),
            selected: 0,
            start: 0,
        };
        assert!(view_menu.filtered().iter().any(|c| c.id == "view"));
    }
}
