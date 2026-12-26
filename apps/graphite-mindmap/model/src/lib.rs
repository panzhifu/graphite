//! Branches use ordinary persistent edges with a distinct kind. Group membership
//! stays independent, and cross-links never participate in tree navigation.
use std::collections::{BTreeMap, BTreeSet};

use pg_model::{
    Conflict, Document, EdgeFlags, Fixed, KindId, NodeFlags, NodeId, Point2D, Rect, Size2D,
    SpatialIndex, Transform2D,
};

mod folding;
mod gesture;
mod layout;
mod movement;
pub use folding::branch_collapsed;
pub use gesture::MindmapTool;
pub use layout::layout_right;
pub use movement::{SubtreeMove, plan_shortcut_move};

// Persisted by pre-migration canvases as the fourth node flag.
pub const BRANCH_COLLAPSED: NodeFlags = NodeFlags::from_bits(1 << 3);

#[derive(Debug)]
struct Rules;

/// Install branch validation and folding on a new or deserialized document.
/// Clones inherit the rules. Snapshots keep the graph and flags only.
#[must_use]
pub fn attach(doc: Document) -> Document {
    doc.with_rules(&Rules)
}

impl pg_model::DocumentRules for Rules {
    fn visibility(&self, doc: &Document) -> pg_model::NodeVisibility {
        folding::read_folding(doc)
    }

    fn validate_edge(
        &self,
        doc: &Document,
        command: &pg_model::ResolvedCommand,
    ) -> Result<(), Conflict> {
        use pg_model::ResolvedCommand::*;
        match command {
            AddEdge {
                kind,
                source,
                target,
                ..
            } if *kind == BRANCH => validate_branch(doc, *source, *target),
            ConnectPorts { kind, .. } if *kind == BRANCH => Err(no_ports()),
            ReconnectPorts { id, .. } if doc.edges().get(*id).is_some_and(|e| e.kind == BRANCH) => {
                Err(no_ports())
            }
            _ => Ok(()),
        }
    }
}

fn no_ports() -> Conflict {
    Conflict::Invalid {
        reason: "mind map branches do not use ports".into(),
    }
}

pub const BRANCH: KindId = KindId::from_u128(0x6772617068697465_6d696e646d617001);
const HORIZONTAL_GAP: Fixed = Fixed::from_raw(60 * Fixed::ONE.raw());
const VERTICAL_GAP: Fixed = Fixed::from_raw(24 * Fixed::ONE.raw());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Default)]
struct Branches {
    // A second incoming branch invalidates the target even in imported data.
    incoming: BTreeMap<NodeId, Option<NodeId>>,
    children: BTreeMap<NodeId, Vec<NodeId>>,
    hidden_branches: BTreeSet<NodeId>,
}

impl Branches {
    fn read(doc: &Document) -> Self {
        let mut tree = Self::default();
        for (_, edge) in doc.edges().iter().filter(|(_, edge)| edge.kind == BRANCH) {
            if edge.flags.contains(EdgeFlags::HIDDEN) {
                tree.hidden_branches.insert(edge.target);
            }
            tree.incoming
                .entry(edge.target)
                .and_modify(|parent| *parent = None)
                .or_insert(Some(edge.source));
            tree.children
                .entry(edge.source)
                .or_default()
                .push(edge.target);
        }
        tree
    }

    fn checked_children(&self, parent: NodeId) -> Option<&[NodeId]> {
        let children = self
            .children
            .get(&parent)
            .map(Vec::as_slice)
            .unwrap_or_default();
        children
            .iter()
            .all(|id| self.incoming.get(id) == Some(&Some(parent)))
            .then_some(children)
    }

    fn root(&self, doc: &Document, mut id: NodeId) -> Option<NodeId> {
        // A valid path cannot traverse more edges than there are children.
        for _ in 0..=self.incoming.len() {
            doc.nodes().get(id)?;
            match self.incoming.get(&id) {
                None => return Some(id),
                Some(parent) => id = (*parent)?,
            }
        }
        None
    }

    fn visible_children(&self, doc: &Document, id: NodeId) -> Vec<NodeId> {
        let mut children: Vec<_> = self
            .children
            .get(&id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|child| {
                self.incoming.get(child) == Some(&Some(id)) && doc.is_node_visible(*child)
            })
            .collect();
        children.sort_by_key(|&child| {
            (
                doc.spatial()
                    .bounds_of(child)
                    .map(|bounds| bounds.rect.center().y),
                child,
            )
        });
        children
    }
}

// Saturation could clip one topic and change its offset from the rest.
fn add(a: Fixed, b: Fixed) -> Option<Fixed> {
    a.raw().checked_add(b.raw()).map(Fixed::from_raw)
}

fn movable_topic(doc: &Document, id: NodeId) -> Option<Transform2D> {
    let node = doc.nodes().get(id)?;
    // Group auto-fit or moving a container could also move unrelated nodes.
    if node.flags.contains(NodeFlags::LOCKED)
        || node.flags.contains(NodeFlags::HIDDEN)
        || node.parent.is_some()
        || !node.children.is_empty()
        || pg_model::is_group(node)
        || node.transform.size.width <= Fixed::ZERO
        || node.transform.size.height <= Fixed::ZERO
    {
        return None;
    }
    Some(node.transform)
}

fn checked_bounds(bounds: &SpatialIndex, id: NodeId, rotation: Fixed) -> Option<Rect> {
    let rect = bounds.bounds_of(id)?.rect;
    if rect.size.width <= Fixed::ZERO || rect.size.height <= Fixed::ZERO {
        return None;
    }
    if !rotation.is_zero() && (rect.origin.x == Fixed::MIN || rect.origin.y == Fixed::MIN) {
        return None;
    }
    add(rect.origin.x, rect.size.width)?;
    add(rect.origin.y, rect.size.height)?;
    Some(rect)
}

fn validate_branch(doc: &Document, source: NodeId, target: NodeId) -> Result<(), Conflict> {
    let tree = Branches::read(doc);
    if tree.incoming.contains_key(&target) {
        return Err(Conflict::Invalid {
            reason: "mind map topic already has a parent".into(),
        });
    }
    // A parentless target can only be an ancestor if it is the source's root.
    if tree.root(doc, source).is_none_or(|root| root == target) {
        return Err(Conflict::Invalid {
            reason: "invalid or cyclic mind map branch".into(),
        });
    }
    Ok(())
}

/// Resolve a unique parent only when the entire path to the root is valid.
pub fn parent(doc: &Document, id: NodeId) -> Option<NodeId> {
    let tree = Branches::read(doc);
    tree.root(doc, id)?;
    *tree.incoming.get(&id)?
}

/// Left/right follow parent and first child. Up/down visit adjacent siblings
/// in visual order. Reaching an endpoint leaves selection to the caller.
pub fn navigate(doc: &Document, id: NodeId, direction: Direction) -> Option<NodeId> {
    if !doc.is_node_visible(id) {
        return None;
    }
    let tree = Branches::read(doc);
    tree.root(doc, id)?;
    if direction == Direction::Right {
        return tree.visible_children(doc, id).first().copied();
    }
    let parent = (*tree.incoming.get(&id)?)?;
    if direction == Direction::Left {
        return doc.is_node_visible(parent).then_some(parent);
    }
    let siblings = tree.visible_children(doc, parent);
    let index = siblings.iter().position(|&child| child == id)?;
    let target = if direction == Direction::Up {
        index.checked_sub(1)?
    } else {
        index + 1
    };
    siblings.get(target).copied()
}

/// Place a new topic in world coordinates without moving existing branches.
/// Append below the complete descendant block, then skip occupied rows from
/// neighbouring branches and unrelated canvas nodes in this column.
pub fn child_position(doc: &Document, parent: NodeId, size: Size2D) -> Option<Point2D> {
    if size.width <= Fixed::ZERO || size.height <= Fixed::ZERO {
        return None;
    }
    let tree = Branches::read(doc);
    tree.root(doc, parent)?;
    let bounds = doc.spatial().bounds_of(parent)?.rect;
    let gap = VERTICAL_GAP;
    let x = bounds.max().x + HORIZONTAL_GAP;
    let mut y = bounds.center().y - size.height / Fixed::from_f64(2.);
    let mut stack = vec![parent];
    let mut seen = BTreeSet::new();
    while let Some(node) = stack.pop() {
        if !seen.insert(node) {
            return None;
        }
        if node != parent {
            y = y.max(doc.spatial().bounds_of(node)?.rect.max().y + gap);
        }
        if let Some(children) = tree.children.get(&node) {
            stack.extend(children);
        }
    }
    let mut occupied: Vec<_> = doc
        .nodes()
        .iter()
        .filter_map(|(key, _)| {
            let rect = doc.spatial().bounds_of(NodeId::from_u128(*key))?.rect;
            (rect.max().x >= x && rect.min().x <= x + size.width)
                .then_some((rect.min().y, rect.max().y))
        })
        .collect();
    occupied.sort_unstable();
    for (top, bottom) in occupied {
        if y + size.height + gap <= top {
            break;
        }
        y = y.max(bottom + gap);
    }
    (x + size.width > x && y + size.height > y).then_some(Point2D::new(x, y))
}

#[cfg(test)]
mod tests;
