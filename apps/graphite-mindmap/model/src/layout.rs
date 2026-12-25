use std::ops::Range;

use super::{Branches, HORIZONTAL_GAP, VERTICAL_GAP, add, checked_bounds, movable_topic};
use pg_model::{Document, Fixed, NodeId, Point2D, Rect, ResolvedCommand, SpatialIndex};

struct Topic {
    id: NodeId,
    rect: Rect,
    children: Range<usize>,
    children_height: Fixed,
}

impl Topic {
    fn read(doc: &Document, bounds: &SpatialIndex, id: NodeId) -> Option<Self> {
        Some(Self {
            id,
            rect: checked_bounds(bounds, id, movable_topic(doc, id)?.rotation)?,
            children: 0..0,
            children_height: Fixed::ZERO,
        })
    }

    fn height(&self) -> Fixed {
        self.rect.size.height.max(self.children_height)
    }
}

fn half(length: Fixed) -> Fixed {
    Fixed::from_raw(length.raw() / 2)
}

fn read_tree(doc: &Document, selected: NodeId, bounds: &SpatialIndex) -> Option<Vec<Topic>> {
    if !doc.is_node_visible(selected) {
        return None;
    }
    let tree = Branches::read(doc);
    let root = tree.root(doc, selected)?;
    tree.children.get(&root)?;

    // Breadth-first storage keeps each sibling set contiguous. Validate all
    // branches, including those outside the selected topic's ancestor path.
    let mut topics = vec![Topic::read(doc, bounds, root)?];
    let mut index = 0;
    while index < topics.len() {
        let parent = topics[index].id;
        let children = tree.checked_children(parent)?;
        if !children.is_empty() {
            let start = topics.len();
            for &id in children {
                topics.push(Topic::read(doc, bounds, id)?);
            }
            topics[start..].sort_unstable_by_key(|t| (t.rect.center().y, t.id));
            topics[index].children = start..topics.len();
        }
        index += 1;
    }
    Some(topics)
}

/// Plan one rightward layout from any topic, using the canvas's measured
/// bounds but preserving the stored transforms except for position. Returns
/// None for an isolated node or unsafe tree, and no commands if already tidy.
pub fn layout_right(
    doc: &Document,
    selected: NodeId,
    bounds: &SpatialIndex,
) -> Option<Vec<ResolvedCommand>> {
    let mut topics = read_tree(doc, selected, bounds)?;
    for index in (0..topics.len()).rev() {
        let mut height = Fixed::ZERO;
        for child in &topics[topics[index].children.clone()] {
            if !height.is_zero() {
                height = add(height, VERTICAL_GAP)?;
            }
            height = add(height, child.height())?;
        }
        topics[index].children_height = height;
    }

    let mut commands = Vec::new();
    for index in 0..topics.len() {
        let parent = &topics[index];
        if parent.children.is_empty() {
            continue;
        }
        let x = add(parent.rect.max().x, HORIZONTAL_GAP)?;
        let mut top = add(parent.rect.center().y, -half(parent.children_height))?;
        let children = parent.children.clone();
        for (i, child) in topics[children].iter_mut().enumerate() {
            if i != 0 {
                top = add(top, VERTICAL_GAP)?;
            }
            let y = add(top, half(child.height()) - half(child.rect.size.height))?;
            top = add(top, child.height())?;
            add(x, child.rect.size.width)?;
            let mut transform = doc.nodes().get(child.id)?.transform;
            // A rotated topic's bounding box can start away from its pivot.
            let offset = child.rect.origin.vector_to(transform.position);
            let position = Point2D::new(add(x, offset.x)?, add(y, offset.y)?);
            child.rect.origin = Point2D::new(x, y);
            if position != transform.position {
                transform.position = position;
                commands.push(ResolvedCommand::SetTransform {
                    id: child.id,
                    transform,
                });
            }
        }
    }
    Some(commands)
}
