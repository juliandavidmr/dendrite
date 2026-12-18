mod inline;
pub use inline::annotate;
mod runtime;
pub use runtime::{EvalContext, EvalError, EvalValue, eval_expr};
mod extract;
pub use extract::extract_vars;
mod view;
pub use view::{ChecklistItem, ControlInput, EvaluatedView, evaluate_view};
mod structure;
pub use structure::{
    DriftReport, compute_drift_signature, detect_drift, detect_suggestion_opportunities,
};
