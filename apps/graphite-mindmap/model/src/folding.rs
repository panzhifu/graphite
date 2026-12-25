use super::{BRANCH_COLLAPSED, Branches};
use pg_model::{Document, NodeId, NodeVisibility};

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

pub(super) fn read_folding(doc: &Document) -> NodeVisibility {
    if !doc
        .nodes()
        .iter()
        .any(|(_, node)| node.flags.contains(BRANCH_COLLAPSED))
    {
        return NodeVisibility::default();
    }
    let tree = Branches::read(doc);
    let mut pending: Vec<_> = tree
        .children
        .keys()
        .filter(|id| !tree.incoming.contains_key(id))
        .map(|&id| (id, false))
        .collect();
    let mut folding = NodeVisibility::default();
    while let Some((id, under_fold)) = pending.pop() {
        let Some(node) = doc.nodes().get(id) else {
            continue;
        };
        if under_fold {
            folding.hidden.insert(id);
        }
        let collapsed = node.flags.contains(BRANCH_COLLAPSED);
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
    Some(doc.visibility().collapsed.contains(&id))
}
