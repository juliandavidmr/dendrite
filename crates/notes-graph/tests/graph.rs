use notes_domain::{DependencyEdge, NoteId};
use notes_graph::{Cycle, DependencyGraph};

#[test]
fn rejects_cycles_and_marks_only_the_transitive_dependents_dirty() {
    let [a, b, c, d] = [1, 2, 3, 4].map(NoteId::from_u128);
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

#[test]
fn prioritizes_visible_dependencies_and_breaks_cycles() {
    let [a, b, c, d] = [1, 2, 3, 4].map(NoteId::from_u128);
    let mut graph = DependencyGraph::default();
    graph.replace_dependencies(c, [b, b]);
    graph.mark_dirty(d);
    assert_eq!(graph.mark_dirty(b).newly_dirty, 2);
    assert_eq!(graph.recompute_order(&[c]), [b, c, d]);
    graph.replace_dependencies(b, [c]);
    graph.replace_dependencies(a, [a]);
    assert_eq!(
        graph
            .detect_cycles()
            .into_iter()
            .map(|cycle| cycle.path)
            .collect::<Vec<_>>(),
        [vec![a, a], vec![b, c, b]]
    );
    assert_eq!(graph.mark_dirty(a).cycles[0].path, [a, a]);
    assert!(graph.clear_dirty(a));
    let update = graph.mark_dirty(c);
    assert_eq!(update.newly_dirty, 0);
    assert_eq!(update.cycles[0].path, [c, b, c]);
    assert_eq!(graph.recompute_order(&[c]), [b, c, d]);
    graph.replace_dependencies(c, []);
    graph.clear_dirty(b);
    graph.clear_dirty(c);
    assert_eq!(graph.mark_dirty(b).newly_dirty, 1);
    assert!(!graph.is_dirty(c));
}
