use std::ops::Range;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NoteId(pub Uuid);

impl NoteId {
    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub id: NoteId,
    pub markdown: String,
    pub sync: SyncMeta,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SyncMeta {
    pub revision: i64,
    pub modified_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlineAnnotation {
    pub source_bytes: Range<usize>,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub label: String,
    pub view: ViewSpec,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewSpec {
    pub label: String,
    pub primitive: ViewPrimitive,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ViewPrimitive {
    Metric { value: Expr },
    List { items: Vec<Expr> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    Text(String),
    Number(f64),
    NoteText(NoteId),
    Add(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DependencyEdge {
    pub dependent: NoteId,
    pub dependency: NoteId,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TaskCategory {
    Suggestion,
    ViewCompilation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderConfig {
    CloudByok {
        endpoint: String,
        key_reference: String,
    },
    Ollama {
        endpoint: String,
    },
    DesktopCli(DesktopCli),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopCli {
    Claude,
    Codex,
    Grok,
    OpenCode,
}
