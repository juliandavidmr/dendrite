use notes_domain::InlineAnnotation;
pub use notes_domain::NoteId;
pub use notes_graph::DependencyGraph;

/// Rust entry point for the web core spike, not a browser UI.
pub fn annotate_note(markdown: &str) -> Vec<InlineAnnotation> {
    notes_eval::annotate(markdown)
}
