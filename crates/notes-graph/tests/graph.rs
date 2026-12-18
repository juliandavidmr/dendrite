use notes_domain::{DependencyEdge, NoteId};
use notes_graph::{Cycle, DependencyGraph};

#[test]
fn rejects_cycles_and_marks_only_the_transitive_dependents_dirty() {
    let [a, b, c, d] = [1, 2, 3, 4].map(|id| NoteId::from_u128(id));
    let mut graph = DependencyGraph::default();
    let edge = |dependency, dependent| DependencyEdge {
        dependency,
        dependent,
    };
    assert_eq!(graph.add_edge(edge(a, b)), Ok(true));
    assert_eq!(graph.add_edge(edge(b, c)), Ok(true));
    assert_eq!(graph.add_edge(edge(a, b)), Ok(false));
    assert_eq!(graph.add_edge(edge(c, a)), Err(Cycle));
    assert_eq!(graph.add_edge(edge(d, d)), Err(Cycle));
    assert_eq!(graph.invalidate(a), 3);
    assert_eq!(graph.invalidate(a), 0);
    assert!(graph.is_dirty(c));
    assert!(!graph.is_dirty(d));
    assert!(graph.mark_clean(c));
    assert_eq!(graph.invalidate(a), 1);
    assert!(graph.is_dirty(c));
}
