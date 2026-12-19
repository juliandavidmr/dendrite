mod number;
pub use number::{
    NumberFormat, ParsedNumber, format_like_template, format_number, normalize_zero, parse_number,
    smart_step,
};
mod document;
pub use document::{
    ChecklistSpan, DocumentEdit, DocumentInput, DocumentModel, TableCellSpan,
    apply_document_edits, normalize_base_key, normalize_key, parse_document, split_label_unit,
};
mod inline;
pub use inline::annotate;
mod runtime;
pub use runtime::{EvalContext, EvalError, EvalValue, eval_expr};
mod extract;
pub use extract::{extract_note_key_values, extract_vars};
mod view;
pub use view::{ChecklistItem, ControlInput, EvaluatedView, evaluate_view};
mod structure;
pub use structure::{
    DriftReport, compute_drift_signature, detect_drift, detect_suggestion_opportunities,
};
mod block_eval;
pub use block_eval::{BindingResolution, BlockDocumentModel, apply_edits_to_blocks};
