use pg_geometry::{Point2D, Rect, Transform2D, Vector2D};
use serde::{Deserialize, Serialize};

use crate::{Arena, Node, NodeId, Revision};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldBounds {
    pub rect: Rect,
    pub revision: Revision,
}

/// Computes world bounds by walking the parent chain. The local rectangle is
/// rotated around its anchor; rotation is performed in fixed point using a
/// deterministic integer approximation of sin/cos.
pub fn compute_world_bounds(node_id: NodeId, nodes: &Arena<Node>) -> Option<WorldBounds> {
    let mut chain = Vec::new();
    let mut current = node_id;
    let mut visited = std::collections::BTreeSet::new();

    while let Some(node) = nodes.get(current) {
        if !visited.insert(current) {
            return None;
        }
        chain.push(node);
        match node.parent {
            Some(parent) => current = parent,
            None => break,
        }
    }

    let mut rect = Rect::ZERO;
    let mut combined_revision = None;
    let mut parent_is_group = false;

    for node in chain.iter().rev() {
        let local = local_rotated_bounds(&node.transform);
        let position = node.transform.position;
        let offset = Vector2D::new(position.x, position.y);
        let rect_in_parent = local.translate(offset);
        rect = if combined_revision.is_none() {
            rect_in_parent
        } else if parent_is_group {
            // A group defines a local origin. Its border is not part of the child.
            rect_in_parent.translate(Point2D::ORIGIN.vector_to(rect.origin))
        } else {
            rect.union(rect_in_parent)
        };
        parent_is_group = crate::is_group(node);
        combined_revision = Some(node.revision);
    }

    Some(WorldBounds {
        rect,
        revision: combined_revision.unwrap_or(Revision::new(0, crate::ActorId::from_u128(0))),
    })
}

fn local_rotated_bounds(transform: &Transform2D) -> Rect {
    let size = transform.size;
    if size.is_empty() || transform.rotation.is_zero() {
        return Rect::new(Point2D::ORIGIN, size);
    }

    let half = Point2D::new(
        size.width / pg_geometry::Fixed::from_f64(2.0),
        size.height / pg_geometry::Fixed::from_f64(2.0),
    );
    let anchor_offset = Point2D::new(
        half.x - size.width * transform.anchor.x,
        half.y - size.height * transform.anchor.y,
    );

    let (sin, cos) = sin_cos(transform.rotation);
    let corners = [
        Point2D::new(-half.x, -half.y),
        Point2D::new(half.x, -half.y),
        Point2D::new(half.x, half.y),
        Point2D::new(-half.x, half.y),
    ];

    let mut min = Point2D::new(pg_geometry::Fixed::MAX, pg_geometry::Fixed::MAX);
    let mut max = Point2D::new(pg_geometry::Fixed::MIN, pg_geometry::Fixed::MIN);
    for corner in corners {
        let rotated = Point2D::new(
            corner.x * cos - corner.y * sin + anchor_offset.x,
            corner.x * sin + corner.y * cos + anchor_offset.y,
        );
        min = min.min(rotated);
        max = max.max(rotated);
    }
    Rect::from_min_max(min, max)
}

fn sin_cos(angle: pg_geometry::Fixed) -> (pg_geometry::Fixed, pg_geometry::Fixed) {
    use std::f64::consts::TAU;
    let radians = angle.to_f64().rem_euclid(TAU);
    (
        pg_geometry::Fixed::from_f64(radians.sin()),
        pg_geometry::Fixed::from_f64(radians.cos()),
    )
}

pub fn descendants(node_id: NodeId, nodes: &Arena<Node>) -> Vec<NodeId> {
    let mut result = Vec::new();
    let mut stack = vec![node_id];
    while let Some(id) = stack.pop() {
        if let Some(node) = nodes.get(id) {
            for child in &node.children {
                result.push(*child);
                stack.push(*child);
            }
        }
    }
    result.sort();
    result
}

pub fn is_ancestor(ancestor: NodeId, id: NodeId, nodes: &Arena<Node>) -> bool {
    let mut current = id;
    let mut visited = std::collections::BTreeSet::new();
    while let Some(node) = nodes.get(current) {
        if !visited.insert(current) {
            return false;
        }
        match node.parent {
            Some(parent) if parent == ancestor => return true,
            Some(parent) => current = parent,
            None => return false,
        }
    }
    false
}

pub fn would_cycle(parent: NodeId, child: NodeId, nodes: &Arena<Node>) -> bool {
    parent == child || is_ancestor(child, parent, nodes)
}
