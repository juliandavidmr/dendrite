use std::collections::{HashMap, HashSet};

use notes_domain::{DependencyEdge, NoteId};

type Edges = HashMap<NoteId, HashSet<NoteId>>;

#[derive(Debug, Eq, PartialEq)]
pub struct Cycle;

#[derive(Debug, Eq, PartialEq)]
pub struct CycleDiagnostic {
    /// Dependency edges in traversal order; the last node repeats the first.
    pub path: Vec<NoteId>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct DirtyPropagation {
    pub newly_dirty: usize,
    pub cycles: Vec<CycleDiagnostic>,
}

#[derive(Default)]
pub struct DependencyGraph {
    downstream: Edges,
    upstream: Edges,
    dirty: HashSet<NoteId>,
}

impl DependencyGraph {
    /// Returns false for an existing edge. A cycle leaves the graph unchanged.
    pub fn add_edge(&mut self, edge: DependencyEdge) -> Result<bool, Cycle> {
        if self
            .downstream
            .get(&edge.dependency)
            .is_some_and(|nodes| nodes.contains(&edge.dependent))
        {
            return Ok(false);
        }
        if self.reaches(edge.dependent, edge.dependency) {
            return Err(Cycle);
        }
        self.upstream
            .entry(edge.dependent)
            .or_default()
            .insert(edge.dependency);
        Ok(self
            .downstream
            .entry(edge.dependency)
            .or_default()
            .insert(edge.dependent))
    }

    /// Replace just this note's incoming edges. A self-edge represents an
    /// intra-note reference and is diagnosed like any other cycle.
    pub fn replace_dependencies(
        &mut self,
        dependent: NoteId,
        dependencies: impl IntoIterator<Item = NoteId>,
    ) {
        let next: HashSet<_> = dependencies.into_iter().collect();
        let previous = self.upstream.remove(&dependent).unwrap_or_default();
        for dependency in previous.difference(&next) {
            let children = self.downstream.get_mut(dependency).expect("mirrored edge");
            children.remove(&dependent);
            if children.is_empty() {
                self.downstream.remove(dependency);
            }
        }
        for &dependency in next.difference(&previous) {
            self.downstream
                .entry(dependency)
                .or_default()
                .insert(dependent);
        }
        if !next.is_empty() {
            self.upstream.insert(dependent, next);
        }
    }

    /// Report the directed cycles witnessed by back edges in a depth-first walk.
    pub fn detect_cycles(&self) -> Vec<CycleDiagnostic> {
        let roots = ordered(self.downstream.keys().copied());
        let mut cycles = Vec::new();
        traverse(
            &self.downstream,
            roots,
            |_| true,
            |_| {},
            |path| cycles.push(diagnostic(path)),
        );
        cycles
    }

    /// Marks the root and every reachable dependent, without evaluating any note.
    pub fn mark_dirty(&mut self, root: NoteId) -> DirtyPropagation {
        let previous = self.dirty.len();
        let mut cycles = Vec::new();
        traverse(
            &self.downstream,
            [root],
            |_| true,
            |id| {
                self.dirty.insert(id);
            },
            |path| cycles.push(diagnostic(path)),
        );
        DirtyPropagation {
            newly_dirty: self.dirty.len() - previous,
            cycles,
        }
    }

    pub fn invalidate(&mut self, root: NoteId) -> usize {
        self.mark_dirty(root).newly_dirty
    }

    /// Dirty prerequisites run before each visible note; unrelated work follows.
    /// A cyclic back edge is skipped for this pass, not removed from the graph.
    pub fn recompute_order(&self, visible: &[NoteId]) -> Vec<NoteId> {
        let roots = visible
            .iter()
            .copied()
            .chain(ordered(self.dirty.iter().copied()));
        let mut order = Vec::with_capacity(self.dirty.len());
        traverse(
            &self.upstream,
            roots,
            |id| self.is_dirty(id),
            |id| order.push(id),
            |_| {},
        );
        order
    }

    pub fn is_dirty(&self, note: NoteId) -> bool {
        self.dirty.contains(&note)
    }

    pub fn mark_clean(&mut self, note: NoteId) -> bool {
        self.clear_dirty(note)
    }

    pub fn clear_dirty(&mut self, note: NoteId) -> bool {
        self.dirty.remove(&note)
    }

    fn reaches(&self, root: NoteId, target: NoteId) -> bool {
        let mut seen = HashSet::from([root]);
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node == target {
                return true;
            }
            if let Some(children) = self.downstream.get(&node) {
                stack.extend(children.iter().copied().filter(|child| seen.insert(*child)));
            }
        }
        false
    }
}

fn ordered(nodes: impl IntoIterator<Item = NoteId>) -> Vec<NoteId> {
    let mut nodes: Vec<_> = nodes.into_iter().collect();
    nodes.sort_unstable_by_key(|id| id.0);
    nodes
}

fn traverse(
    edges: &Edges,
    roots: impl IntoIterator<Item = NoteId>,
    include: impl Fn(NoteId) -> bool,
    mut finish: impl FnMut(NoteId),
    mut cycle: impl FnMut(&[NoteId]),
) {
    // Active entries store their stack index; completed entries have no index.
    let mut seen = HashMap::new();
    let mut path = Vec::new();
    for root in roots {
        let mut pending = vec![(root, false)];
        while let Some((node, exiting)) = pending.pop() {
            if exiting {
                path.pop();
                seen.insert(node, None);
                finish(node);
            } else if let Some(&active) = seen.get(&node) {
                if let Some(index) = active {
                    cycle(&path[index..]);
                }
            } else if include(node) {
                seen.insert(node, Some(path.len()));
                path.push(node);
                pending.push((node, true));
                if let Some(children) = edges.get(&node) {
                    pending.extend(
                        ordered(children.iter().copied())
                            .into_iter()
                            .rev()
                            .map(|id| (id, false)),
                    );
                }
            }
        }
    }
}

fn diagnostic(path: &[NoteId]) -> CycleDiagnostic {
    CycleDiagnostic {
        path: path.iter().copied().chain([path[0]]).collect(),
    }
}
