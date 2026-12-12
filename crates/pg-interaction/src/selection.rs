//! Selection state: an ordered set of selected nodes with a stable anchor.

use std::collections::BTreeSet;

use pg_model::NodeId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    nodes: BTreeSet<NodeId>,
    anchor: Option<NodeId>,
}

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.anchor = None;
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains(&id)
    }

    pub fn anchor(&self) -> Option<NodeId> {
        self.anchor
    }

    pub fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.iter().copied()
    }

    pub fn to_vec(&self) -> Vec<NodeId> {
        self.nodes.iter().copied().collect()
    }

    /// Select exactly one node, making it the anchor.
    pub fn select(&mut self, id: NodeId) {
        self.nodes.clear();
        self.nodes.insert(id);
        self.anchor = Some(id);
    }

    /// Add to the selection, updating the anchor.
    pub fn add(&mut self, id: NodeId) {
        self.nodes.insert(id);
        self.anchor = Some(id);
    }

    pub fn remove(&mut self, id: NodeId) {
        self.nodes.remove(&id);
        if self.anchor == Some(id) {
            self.anchor = self.nodes.iter().next().copied();
        }
    }

    pub fn toggle(&mut self, id: NodeId) {
        if self.contains(id) {
            self.remove(id);
        } else {
            self.add(id);
        }
    }

    /// Extend from the anchor to `id` using the provided ordered sequence.
    /// This is how shift-click range selection gets its deterministic content.
    pub fn select_range(&mut self, order: &[NodeId], id: NodeId) {
        if order.is_empty() {
            return;
        }
        let Some(anchor) = self.anchor.or(Some(id)) else {
            return;
        };
        let Some(anchor_index) = order.iter().position(|candidate| *candidate == anchor) else {
            self.select(id);
            return;
        };
        let Some(target_index) = order.iter().position(|candidate| *candidate == id) else {
            self.select(id);
            return;
        };
        let (start, end) = if anchor_index <= target_index {
            (anchor_index, target_index)
        } else {
            (target_index, anchor_index)
        };
        self.nodes.clear();
        for candidate in &order[start..=end] {
            self.nodes.insert(*candidate);
        }
    }

    /// Replace contents with a set of ids (e.g. from a marquee rectangle).
    pub fn set(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        self.nodes = ids.into_iter().collect();
        self.anchor = self.nodes.iter().next().copied();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: u128) -> NodeId {
        NodeId::from_u128(value)
    }

    #[test]
    fn select_add_remove_and_toggle() {
        let mut selection = Selection::new();
        selection.select(id(1));
        assert_eq!(selection.to_vec(), vec![id(1)]);
        assert_eq!(selection.anchor(), Some(id(1)));

        selection.add(id(2));
        assert_eq!(selection.to_vec(), vec![id(1), id(2)]);
        assert_eq!(selection.anchor(), Some(id(2)));

        selection.toggle(id(1));
        assert_eq!(selection.to_vec(), vec![id(2)]);
        selection.toggle(id(1));
        assert_eq!(selection.to_vec(), vec![id(1), id(2)]);

        selection.remove(id(2));
        assert_eq!(selection.anchor(), Some(id(1)));
    }

    #[test]
    fn range_selection_uses_ordering() {
        let order = vec![id(1), id(2), id(3), id(4)];
        let mut selection = Selection::new();
        selection.select(id(2));
        selection.select_range(&order, id(4));
        assert_eq!(selection.to_vec(), vec![id(2), id(3), id(4)]);
        assert_eq!(selection.anchor(), Some(id(2)));
    }

    #[test]
    fn set_and_clear() {
        let mut selection = Selection::new();
        selection.set([id(5), id(3)]);
        assert_eq!(selection.to_vec(), vec![id(3), id(5)]);
        selection.clear();
        assert!(selection.is_empty());
        assert_eq!(selection.anchor(), None);
    }
}
