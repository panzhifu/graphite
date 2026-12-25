use super::{Branches, add, checked_bounds, movable_topic};
use pg_model::{Document, DocumentId, NodeId, Point2D, SpatialIndex, Transform2D, Vector2D};

/// A validated branch at the start of a move. Measured bounds constrain the
/// displacement, while the stored transforms retain the authored sizes.
#[derive(Debug, Clone)]
pub struct SubtreeMove {
    document: DocumentId,
    version: u64,
    originals: Vec<(NodeId, Transform2D)>,
    min: Point2D,
    max: Point2D,
}

impl SubtreeMove {
    /// Include the selected topic and all its descendants. A leaf is a valid
    /// subtree, but an isolated canvas node has no mind map relationship.
    pub fn new(doc: &Document, selected: NodeId, bounds: &SpatialIndex) -> Option<Self> {
        if !doc.is_node_visible(selected) {
            return None;
        }
        let tree = Branches::read(doc);
        if tree.root(doc, selected)? == selected && !tree.children.contains_key(&selected) {
            return None;
        }
        let mut originals = Vec::new();
        let mut min = doc.nodes().get(selected)?.transform.position;
        let mut max = min;
        let mut pending = vec![selected];
        while let Some(id) = pending.pop() {
            if tree.hidden_branches.contains(&id) {
                return None;
            }
            let transform = movable_topic(doc, id)?;
            min = min.min(transform.position);
            max = max.max(transform.position);
            for index in [doc.spatial(), bounds] {
                let rect = checked_bounds(index, id, transform.rotation)?;
                min = min.min(rect.min());
                max = max.max(rect.max());
            }
            originals.push((id, transform));
            // The path to the root is acyclic. Re-entering any descendant
            // would require a second incoming edge, rejected here.
            pending.extend(tree.checked_children(id)?);
        }
        Some(Self {
            document: doc.id,
            version: doc.state_version(),
            originals,
            min,
            max,
        })
    }

    pub fn is_current(&self, doc: &Document) -> bool {
        self.document == doc.id && self.version == doc.state_version()
    }

    /// Always translate from the initial positions. A zero or unrepresentable
    /// displacement clears any prior preview and produces no edits.
    pub fn translated(&self, delta: Vector2D) -> Vec<(NodeId, Transform2D)> {
        if delta == Vector2D::ZERO
            || [self.min, self.max]
                .iter()
                .any(|p| add(p.x, delta.x).is_none() || add(p.y, delta.y).is_none())
        {
            return Vec::new();
        }
        self.originals
            .iter()
            .map(|&(id, mut transform)| {
                transform.position = transform.position + delta;
                (id, transform)
            })
            .collect()
    }
}
