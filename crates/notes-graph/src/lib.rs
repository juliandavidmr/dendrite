use std::collections::{HashMap, HashSet};

use notes_domain::{DependencyEdge, NoteId};

#[derive(Debug, Eq, PartialEq)]
pub struct Cycle;

#[derive(Default)]
pub struct DependencyGraph {
    downstream: HashMap<NoteId, HashSet<NoteId>>,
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
        if !self.walk(edge.dependent, |id| id != edge.dependency) {
            return Err(Cycle);
        }
        Ok(self
            .downstream
            .entry(edge.dependency)
            .or_default()
            .insert(edge.dependent))
    }

    /// Marks the root and every reachable dependent, returning the newly dirty count.
    pub fn invalidate(&mut self, root: NoteId) -> usize {
        let previous = self.dirty.len();
        Self::visit(&self.downstream, root, |id| {
            self.dirty.insert(id);
            true
        });
        self.dirty.len() - previous
    }

    pub fn is_dirty(&self, note: NoteId) -> bool {
        self.dirty.contains(&note)
    }

    pub fn mark_clean(&mut self, note: NoteId) -> bool {
        self.dirty.remove(&note)
    }

    fn walk(&self, root: NoteId, visit: impl FnMut(NoteId) -> bool) -> bool {
        Self::visit(&self.downstream, root, visit)
    }

    fn visit(
        downstream: &HashMap<NoteId, HashSet<NoteId>>,
        root: NoteId,
        mut visit: impl FnMut(NoteId) -> bool,
    ) -> bool {
        let mut seen = HashSet::from([root]);
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if !visit(node) {
                return false;
            }
            if let Some(children) = downstream.get(&node) {
                stack.extend(children.iter().copied().filter(|child| seen.insert(*child)));
            }
        }
        true
    }
}
