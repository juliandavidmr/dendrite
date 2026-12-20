pub mod blocks;

use std::{collections::BTreeMap, fmt, ops::Range};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use blocks::*;

pub const MAX_FOLDER_DEPTH: usize = 200;
pub const MAX_NOTE_HIERARCHY_DEPTH: usize = 200;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FolderId(pub Uuid);

impl FolderId {
    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub name: String,
    pub parent_id: Option<FolderId>,
    pub sort_order: i64,
    pub created_at_ms: i64,
    pub modified_at_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NoteId(pub Uuid);

impl NoteId {
    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ViewSpecId(pub Uuid);

impl ViewSpecId {
    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: NoteId,
    pub title: String,
    pub markdown: String,
    #[serde(default)]
    pub document: Option<BlockDocument>,
    #[serde(default)]
    pub folder_id: Option<FolderId>,
    #[serde(default)]
    pub parent_note_id: Option<NoteId>,
    pub sync: SyncMeta,
}

impl Note {
    pub fn resolved_document(&self) -> BlockDocument {
        self.document
            .clone()
            .unwrap_or_else(|| BlockDocument::from_markdown(&self.markdown))
    }

    pub fn set_document(&mut self, document: BlockDocument) {
        let persisted = document.without_ephemeral_views();
        self.markdown = persisted.to_markdown();
        self.document = Some(persisted);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncMeta {
    pub revision: i64,
    pub modified_at_ms: i64,
    pub created_at_ms: i64,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InlineAnnotation {
    /// UTF-8 byte offsets in the source note.
    pub source_bytes: Range<usize>,
    /// Zero-based source line.
    pub line: usize,
    pub expression: String,
    pub display: String,
    pub value: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: String,
    pub label: String,
    pub description: String,
    /// UTF-8 byte offsets in the source note.
    pub source_selection: Option<Range<usize>>,
    /// Zero-based lines of the source note the suggestion was derived from, sorted, so the
    /// editor can mark where it came from. Empty when it reads the note as a whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origin_lines: Vec<usize>,
    pub view: ViewSpec,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum InlineCalcKind {
    #[default]
    Equality,
    Projection,
    Notice,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompiledInlineCalc {
    /// Zero-based line index in the source note.
    pub line: usize,
    #[serde(default)]
    pub kind: InlineCalcKind,
    pub formula: String,
    pub display: String,
    pub value: Option<f64>,
    #[serde(default)]
    pub extraction_rules: Vec<ExtractionRule>,
    #[serde(default)]
    pub expr: Option<Expr>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProactiveAnalysis {
    #[serde(default)]
    pub inline_calcs: Vec<CompiledInlineCalc>,
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewSpec {
    pub id: ViewSpecId,
    pub source_note: NoteId,
    pub label: String,
    pub pinned: bool,
    pub referenced_notes: Vec<NoteId>,
    pub extraction_rules: Vec<ExtractionRule>,
    pub drift_signature: String,
    #[serde(default)]
    pub anchor_line: Option<usize>,
    #[serde(default)]
    pub anchor_block: Option<BlockId>,
    pub primitive: ViewPrimitive,
    pub controls_state: BTreeMap<String, ControlValue>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SourceBinding {
    Key(String),
    BlockValue { block_id: BlockId, key: String },
    TableCell { row_key: String, column: String },
    ChecklistItem { index: usize },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ExtractionRule {
    KeyValueNumbers {
        pattern: String,
        output_var: String,
    },
    LineItems {
        pattern: String,
        fields: Vec<String>,
        output_var: String,
    },
    TableRows {
        columns: Vec<String>,
        output_var: String,
    },
    NoteReference {
        note_id: NoteId,
        alias: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ViewPrimitive {
    Stack {
        direction: LayoutDirection,
        children: Vec<ViewPrimitive>,
    },
    Metric {
        label: String,
        value: Expr,
        unit: Option<String>,
    },
    GroupedList {
        group_by: String,
        sort_by: Option<String>,
        descending: bool,
        items: Expr,
    },
    Table {
        columns: Vec<TableColumn>,
        rows: Expr,
        sort_by: Option<String>,
        descending: bool,
    },
    Checklist {
        items: Expr,
    },
    SimpleChart {
        kind: ChartKind,
        title: String,
        x_field: String,
        y_field: String,
        data: Expr,
    },
    FilterBar {
        target_var: String,
        placeholder: String,
    },
    Slider {
        id: String,
        label: String,
        min: f64,
        max: f64,
        step: f64,
        default_value: f64,
        #[serde(default)]
        bind: Option<SourceBinding>,
    },
    Button {
        id: String,
        label: String,
        action: ButtonAction,
    },
    Select {
        id: String,
        label: String,
        options: Vec<String>,
        default_value: String,
        #[serde(default)]
        bind: Option<SourceBinding>,
    },
    Checkbox {
        id: String,
        label: String,
        default_value: bool,
        #[serde(default)]
        bind: Option<SourceBinding>,
    },
    RadioGroup {
        id: String,
        label: String,
        options: Vec<String>,
        default_value: String,
        #[serde(default)]
        bind: Option<SourceBinding>,
    },
    TextInput {
        id: String,
        label: String,
        placeholder: String,
        default_value: String,
        #[serde(default)]
        bind: Option<SourceBinding>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum LayoutDirection {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TableColumn {
    pub field: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ChartKind {
    Bar,
    Line,
    Pie,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ButtonAction {
    Recompile,
    ApplyToNote,
    ResetControls,
    SetControl {
        control_id: String,
        value: ControlValue,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ControlValue {
    Text(String),
    Number(f64),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    Text(String),
    Number(f64),
    Bool(bool),
    Var(String),
    Control(String),
    NoteText(NoteId),
    NoteVar {
        note_id: NoteId,
        var: String,
    },
    Field {
        target: Box<Expr>,
        field: String,
    },
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Div(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Sum(Box<Expr>),
    Avg(Box<Expr>),
    Min(Box<Expr>),
    Max(Box<Expr>),
    Count(Box<Expr>),
    Filter {
        input: Box<Expr>,
        field: String,
        op: CompareOp,
        value: Box<Expr>,
    },
    SortBy {
        input: Box<Expr>,
        field: String,
        descending: bool,
    },
    GroupBy {
        input: Box<Expr>,
        field: String,
    },
    If {
        cond: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
    },
    Compare {
        left: Box<Expr>,
        op: CompareOp,
        right: Box<Expr>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DependencyEdge {
    pub dependent: NoteId,
    pub dependency: NoteId,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum TaskCategory {
    Suggestion,
    ViewCompilation,
    DriftRecompilation,
    ViewRefinement,
    NoteDisambiguation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CloudProviderKind {
    OpenAi,
    Anthropic,
    Gemini,
    OpenAiCompatible,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum ProviderConfig {
    CloudByok {
        kind: CloudProviderKind,
        endpoint: String,
        model: String,
        api_key_env: String,
        /// Serialized with this configuration; prefer the environment reference.
        inline_api_key: Option<String>,
    },
    Ollama {
        endpoint: String,
        model: String,
        #[serde(default)]
        enabled: bool,
    },
    DesktopCli {
        cli: DesktopCli,
        model: Option<String>,
        extra_args: Vec<String>,
    },
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Endpoints, inline keys, and CLI arguments may contain credentials.
        let variant = match self {
            Self::CloudByok { .. } => "CloudByok",
            Self::Ollama { .. } => "Ollama",
            Self::DesktopCli { .. } => "DesktopCli",
        };
        f.debug_struct(variant).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DesktopCli {
    Agy,
    Claude,
    Codex,
    Grok,
    OpenCode,
}

const fn default_fast_mode() -> bool {
    true
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AiRoutingConfig {
    #[serde(default)]
    pub routes: BTreeMap<TaskCategory, ProviderConfig>,
    pub default_provider: Option<ProviderConfig>,
    #[serde(default = "default_fast_mode")]
    pub fast_mode: bool,
}

impl Default for AiRoutingConfig {
    fn default() -> Self {
        Self {
            routes: BTreeMap::new(),
            default_provider: None,
            fast_mode: true,
        }
    }
}

impl AiRoutingConfig {
    /// Returns the configured provider; adapters must still enforce platform and opt-in rules.
    pub fn route(&self, category: TaskCategory) -> Option<&ProviderConfig> {
        self.routes
            .get(&category)
            .or(self.default_provider.as_ref())
    }
}
