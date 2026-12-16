use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use super::Branches;
use crate::{Document, EdgeFlags, EdgeId, NodeFlags, NodeId};

#[derive(Clone, Debug, Default)]
pub(crate) struct FoldedBranches(OnceLock<Arc<Folding>>);

#[derive(Debug, Default)]
struct Folding {
    hidden: BTreeSet<NodeId>,
    collapsed: BTreeSet<NodeId>,
}

impl PartialEq for FoldedBranches {
    fn eq(&self, _: &Self) -> bool {
        // Document equality is independent of whether visibility was queried.
        true
    }
}

impl FoldedBranches {
    pub(crate) fn clear(&mut self) {
        self.0.take();
    }
}

fn valid_children<'a>(
    tree: &'a Branches,
    doc: &'a Document,
    id: NodeId,
) -> impl Iterator<Item = NodeId> + 'a {
    tree.children
        .get(&id)
        .into_iter()
        .flatten()
        .copied()
        .filter(move |child| {
            tree.incoming.get(child) == Some(&Some(id)) && doc.nodes().contains(*child)
        })
}

fn read_folding(doc: &Document) -> Folding {
    if !doc
        .nodes()
        .iter()
        .any(|(_, node)| node.flags.contains(NodeFlags::BRANCH_COLLAPSED))
    {
        return Folding::default();
    }
    let tree = Branches::read(doc);
    let mut pending: Vec<_> = tree
        .children
        .keys()
        .filter(|id| !tree.incoming.contains_key(id))
        .map(|&id| (id, false))
        .collect();
    let mut folding = Folding::default();
    while let Some((id, under_fold)) = pending.pop() {
        let Some(node) = doc.nodes().get(id) else {
            continue;
        };
        if under_fold {
            folding.hidden.insert(id);
        }
        let collapsed = node.flags.contains(NodeFlags::BRANCH_COLLAPSED);
        for child in valid_children(&tree, doc, id) {
            if collapsed {
                folding.collapsed.insert(id);
            }
            pending.push((child, under_fold || collapsed));
        }
    }
    folding
}

/// The fold state of a visible topic with at least one valid branch child.
pub fn branch_collapsed(doc: &Document, id: NodeId) -> Option<bool> {
    if !doc.is_node_visible(id) {
        return None;
    }
    let tree = Branches::read(doc);
    tree.root(doc, id)?;
    valid_children(&tree, doc, id).next()?;
    Some(doc.is_branch_collapsed(id))
}

impl Document {
    fn folding(&self) -> &Folding {
        self.state
            .folded_branches
            .0
            .get_or_init(|| Arc::new(read_folding(self)))
    }

    pub fn is_branch_collapsed(&self, id: NodeId) -> bool {
        self.folding().collapsed.contains(&id)
    }

    /// Whether a topic is hidden by a collapsed BRANCH ancestor.
    pub fn is_branch_hidden(&self, id: NodeId) -> bool {
        self.folding().hidden.contains(&id)
    }

    pub fn is_node_visible(&self, id: NodeId) -> bool {
        self.nodes().get(id).is_some_and(|node| {
            !node.flags.contains(NodeFlags::HIDDEN) && !self.is_branch_hidden(id)
        })
    }

    pub fn is_edge_visible(&self, id: EdgeId) -> bool {
        self.edges().get(id).is_some_and(|edge| {
            !edge.flags.contains(EdgeFlags::HIDDEN)
                && self.is_node_visible(edge.source)
                && self.is_node_visible(edge.target)
        })
    }
}
