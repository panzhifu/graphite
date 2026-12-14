//! Collision resolution over an explicit set of node transforms.
//!
//! Works on a `positions` map rather than the document's spatial index, so it
//! is correct for live previews where node positions have already changed but
//! the committed index still holds their old locations.
//!
//! Mirrors Project Graph: a moved node pushes every overlapping neighbour
//! completely out of the way, and each pushed neighbour recursively pushes
//! the ones it now overlaps (with a visited-set guard against oscillation).

use std::collections::{BTreeMap, BTreeSet};

use pg_geometry::{Rect, Transform2D, Vector2D};

use crate::{Arena, Node, NodeFlags, NodeId};

const MAX_DEPTH: usize = 8;

/// Resolve collisions starting from `instigators`.
///
/// - `positions`: current transform for every participating node.
/// - `nodes`: committed node data (flags / parent links), used to skip hidden
///   and family relationships.
/// - `instigators`: nodes that were moved by the user this gesture.
///
/// Returns the updated positions (instigators unchanged, neighbours pushed).
pub fn resolve_collisions(
    mut positions: BTreeMap<NodeId, Transform2D>,
    nodes: &Arena<Node>,
    instigators: &BTreeSet<NodeId>,
) -> BTreeMap<NodeId, Transform2D> {
    let mut visited: BTreeSet<(NodeId, NodeId)> = BTreeSet::new();
    let mut queue: Vec<NodeId> = instigators.iter().copied().collect();
    let mut depth = 0;

    while !queue.is_empty() && depth < MAX_DEPTH {
        depth += 1;
        let current = queue.remove(0);
        let Some(&self_transform) = positions.get(&current) else {
            continue;
        };
        let self_bounds = Rect::new(self_transform.position, self_transform.size);

        // Snapshot ids to avoid mutating while iterating.
        let others: Vec<NodeId> = positions.keys().copied().collect();
        for other in others {
            if other == current {
                continue;
            }
            // Skip hidden nodes and family (their bounds intentionally overlap).
            let Some(node) = nodes.get(other) else {
                continue;
            };
            if node.flags.contains(NodeFlags::HIDDEN) {
                continue;
            }
            if is_family(current, other, nodes) {
                continue;
            }
            if !visited.insert((current, other)) {
                continue;
            }
            let Some(&other_transform) = positions.get(&other) else {
                continue;
            };
            let other_bounds = Rect::new(other_transform.position, other_transform.size);
            let Some(push) = pg_geometry::separation(self_bounds, other_bounds) else {
                continue;
            };
            let moved = Transform2D {
                position: other_transform.position.translate(push),
                ..other_transform
            };
            positions.insert(other, moved);
            // The pushed node now continues the chain (unless it is another
            // instigator, which would loop back to the dragged group).
            if !instigators.contains(&other) {
                queue.push(other);
            }
        }
    }
    positions
}

fn is_family(a: NodeId, b: NodeId, nodes: &Arena<Node>) -> bool {
    // Walk a's ancestors looking for b, and b's ancestors looking for a.
    let mut cur = nodes.get(a).and_then(|n| n.parent);
    while let Some(p) = cur {
        if p == b {
            return true;
        }
        cur = nodes.get(p).and_then(|n| n.parent);
    }
    let mut cur = nodes.get(b).and_then(|n| n.parent);
    while let Some(p) = cur {
        if p == a {
            return true;
        }
        cur = nodes.get(p).and_then(|n| n.parent);
    }
    false
}

/// Utility used by tests: expected push for two arbitrary transforms.
pub fn push_between(a: Transform2D, b: Transform2D) -> Option<Vector2D> {
    pg_geometry::separation(Rect::new(a.position, a.size), Rect::new(b.position, b.size))
}
