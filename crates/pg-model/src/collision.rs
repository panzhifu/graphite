//! Gesture-local collision geometry. Only moved nodes are reindexed per frame.
use crate::{Arena, Document, Node, NodeFlags, NodeId, SpatialIndex, WorldBounds};
use pg_geometry::{Rect, Transform2D, Vector2D, collision::swept_push, separation};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// How a drag reacts when the moved node would overlap a stationary neighbour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CollisionStrategy {
    /// Push neighbours out of the way, propagating along contact chains.
    #[default]
    Push,
    /// Stop at the first contact; neighbours stay where they are.
    Block,
    /// Ignore collisions and allow overlap.
    None,
}

/// Collision behaviour shared by move, resize and static resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CollisionOptions {
    #[serde(default)]
    pub strategy: CollisionStrategy,
}

impl CollisionOptions {
    pub fn new(strategy: CollisionStrategy) -> Self {
        Self { strategy }
    }
}

#[derive(Debug, Clone)]
pub struct CollisionDrag {
    options: CollisionOptions,
    index: SpatialIndex,
    parents: BTreeMap<NodeId, NodeId>,
    selected: BTreeSet<NodeId>,
    original: BTreeMap<NodeId, Transform2D>,
    changed: BTreeMap<NodeId, Transform2D>,
    delta: Vector2D,
}

impl CollisionDrag {
    /// The layout document includes the host's measured sizes.
    pub fn new(layout: &Document, selected: BTreeSet<NodeId>, options: CollisionOptions) -> Self {
        let original: BTreeMap<_, _> = layout
            .nodes()
            .iter()
            .map(|(key, n)| (NodeId::from_u128(*key), n.transform))
            .collect();
        let mut index = layout.spatial().clone();
        for &id in original.keys() {
            if layout.is_branch_hidden(id) {
                index.remove(id);
            }
        }
        Self::build(layout.nodes(), original, selected, index, options)
    }

    fn build(
        nodes: &Arena<Node>,
        original: BTreeMap<NodeId, Transform2D>,
        mut selected: BTreeSet<NodeId>,
        mut index: SpatialIndex,
        options: CollisionOptions,
    ) -> Self {
        let mut parents = BTreeMap::new();
        for (key, node) in nodes.iter() {
            let id = NodeId::from_u128(*key);
            if let Some(parent) = node.parent {
                parents.insert(id, parent);
            }
            if node.flags.contains(NodeFlags::HIDDEN) {
                index.remove(id);
            }
        }
        selected.retain(|id| index.bounds_of(*id).is_some());
        Self {
            options,
            index,
            parents,
            selected,
            original,
            changed: BTreeMap::new(),
            delta: Vector2D::ZERO,
        }
    }

    /// Absolute pointer displacement since press. Repeated release at the
    /// preview position must not trigger another round of pushes.
    pub fn advance(&mut self, delta: Vector2D) -> &BTreeMap<NodeId, Transform2D> {
        if delta != self.delta {
            let step = delta - self.delta;
            self.delta = delta;
            self.propagate(step);
        }
        &self.changed
    }

    /// Resize previews are absolute. Restore the last displaced neighbours
    /// before solving again so reversing a resize also reverses its pushes.
    pub fn resize(&mut self, id: NodeId, t: Transform2D) -> &BTreeMap<NodeId, Transform2D> {
        for (other, previous) in std::mem::take(&mut self.changed) {
            if let Some(mut bounds) = self.index.bounds_of(other).cloned() {
                let original = self.original[&other];
                if other == id {
                    bounds.rect = Rect::new(original.position, original.size);
                } else {
                    bounds.rect = bounds
                        .rect
                        .translate(previous.position.vector_to(original.position));
                }
                self.index.upsert(other, bounds);
            }
        }
        if !self.selected.contains(&id) || self.original.get(&id) == Some(&t) {
            return &self.changed;
        }
        if let Some(mut bounds) = self.index.bounds_of(id).cloned() {
            bounds.rect = Rect::new(t.position, t.size);
            self.index.upsert(id, bounds);
            self.changed.insert(id, t);
            let old = self.original[&id];
            if t.size.width > old.size.width || t.size.height > old.size.height {
                self.propagate(Vector2D::ZERO);
            }
        }
        &self.changed
    }

    fn translate(&mut self, id: NodeId, motion: Vector2D) {
        if motion == Vector2D::ZERO {
            return;
        }
        let Some(mut bounds) = self.index.bounds_of(id).cloned() else {
            return;
        };
        bounds.rect = bounds.rect.translate(motion);
        self.index.upsert(id, bounds);
        let original = self.original[&id];
        let t = self.changed.entry(id).or_insert(original);
        t.position = t.position.translate(motion);
        if *t == original {
            self.changed.remove(&id);
        }
    }

    fn related(&self, a: NodeId, b: NodeId) -> bool {
        let ancestor = |mut id, target| {
            while let Some(&parent) = self.parents.get(&id) {
                if parent == target {
                    return true;
                }
                id = parent;
            }
            false
        };
        ancestor(a, b) || ancestor(b, a)
    }

    // Each node settles once per step. If the preferred landing is blocked,
    // search monotonically along each axis until clear of all settled nodes.
    fn landing(
        &self,
        id: NodeId,
        rect: Rect,
        push: Vector2D,
        settled: &BTreeSet<NodeId>,
        swept: bool,
    ) -> Vector2D {
        let blockers = |at: Rect| {
            self.index
                .query_rect(at)
                .into_iter()
                .filter_map(|other| {
                    if !settled.contains(&other) || self.related(id, other) {
                        return None;
                    }
                    let b = self.index.bounds_of(other)?.rect;
                    separation(b, at).map(|_| b)
                })
                .collect::<Vec<_>>()
        };
        let target = rect.translate(push);
        let initial = blockers(target);
        if initial.is_empty() {
            return push;
        }
        // Neighbours swept up by one moving face must queue in front of
        // that face, even when a shorter escape exists behind the pointer.
        let forward = if !push.x.is_zero() {
            usize::from(push.x.is_negative())
        } else {
            2 + usize::from(push.y.is_negative())
        };
        let mut best = None;
        for axis in (0..4).map(|i| (forward + i) % 4) {
            let mut at = target;
            let mut hits = initial.clone();
            while !hits.is_empty() {
                let mut next = at.origin;
                for &b in &hits {
                    match axis {
                        0 => next.x = next.x.max(b.max().x),
                        1 => next.x = next.x.min(b.min().x - at.size.width),
                        2 => next.y = next.y.max(b.max().y),
                        _ => next.y = next.y.min(b.min().y - at.size.height),
                    }
                }
                if at.origin == next {
                    break;
                }
                at.origin = next;
                hits = blockers(at);
            }
            if !hits.is_empty() {
                continue;
            }
            let shift = rect.origin.vector_to(at.origin);
            if swept && axis == forward {
                return shift;
            }
            let cost = shift.x.abs() + shift.y.abs();
            if best.is_none_or(|(value, _)| cost < value) {
                best = Some((cost, shift));
            }
        }
        best.map_or(push, |(_, shift)| shift)
    }

    fn restore(&mut self, id: NodeId) {
        let Some(t) = self.original.get(&id).copied() else {
            return;
        };
        if let Some(mut bounds) = self.index.bounds_of(id).cloned() {
            bounds.rect = Rect::new(t.position, t.size);
            self.index.upsert(id, bounds);
        }
        self.changed.remove(&id);
    }

    fn propagate(&mut self, step: Vector2D) {
        let mut settled = self.selected.clone();
        match self.options.strategy {
            CollisionStrategy::None => {
                for &id in &settled {
                    self.translate(id, step);
                }
                return;
            }
            CollisionStrategy::Block => {
                // No pushing: if any selected node would meet a stationary
                // neighbour, stop the whole step (or revert the resize).
                let mut blocked = false;
                for &id in &settled {
                    let Some(start) = self.index.bounds_of(id).map(|b| b.rect) else {
                        continue;
                    };
                    let expanding = motion_is_resize(step, &self.changed, id);
                    let area = start.union(start.translate(step));
                    let hit = self.index.query_rect(area).into_iter().any(|other| {
                        if settled.contains(&other) || self.related(id, other) {
                            return false;
                        }
                        let Some(rect) = self.index.bounds_of(other).map(|b| b.rect) else {
                            return false;
                        };
                        if expanding {
                            let original = self.original[&id];
                            expanding_push(Rect::new(original.position, original.size), start, rect)
                                .is_some()
                        } else {
                            swept_push(start, step, rect).is_some()
                        }
                    });
                    if hit {
                        blocked = true;
                        break;
                    }
                }
                if blocked {
                    if step == Vector2D::ZERO {
                        for &id in &settled {
                            self.restore(id);
                        }
                    }
                    return;
                }
                for &id in &settled {
                    self.translate(id, step);
                }
                return;
            }
            CollisionStrategy::Push => {}
        }
        let mut queue = VecDeque::new();
        for &id in &settled {
            let Some(start) = self.index.bounds_of(id).map(|b| b.rect) else {
                continue;
            };
            self.translate(id, step);
            queue.push_back((id, start, step));
        }
        while let Some((id, start, motion)) = queue.pop_front() {
            let area = start.union(start.translate(motion));
            let expanding = motion_is_resize(motion, &self.changed, id);
            let mut contacts: Vec<_> = self
                .index
                .query_rect(area)
                .into_iter()
                .filter_map(|other| {
                    if settled.contains(&other) || self.related(id, other) {
                        return None;
                    }
                    let rect = self.index.bounds_of(other)?.rect;
                    let push = if expanding {
                        let original = self.original[&id];
                        expanding_push(Rect::new(original.position, original.size), start, rect)?
                    } else {
                        swept_push(start, motion, rect)?
                    };
                    Some((other, rect, push))
                })
                .collect();
            // Nearer contacts travel further. Place them before distant ones.
            contacts.sort_by_key(|(_, _, push)| std::cmp::Reverse(push.x.abs() + push.y.abs()));
            for (other, rect, push) in contacts {
                let shift = self.landing(
                    other,
                    rect,
                    push,
                    &settled,
                    (motion != Vector2D::ZERO && separation(start, rect).is_none()) || expanding,
                );
                self.translate(other, shift);
                settled.insert(other);
                queue.push_back((other, rect, shift));
            }
        }
    }
}

fn motion_is_resize(motion: Vector2D, changed: &BTreeMap<NodeId, Transform2D>, id: NodeId) -> bool {
    motion == Vector2D::ZERO && changed.contains_key(&id)
}

/// The side a neighbour was on before expansion determines which face
/// carries it, even when a single mouse event grows past the entire node.
fn expanding_push(old: Rect, new: Rect, other: Rect) -> Option<Vector2D> {
    let fallback = separation(new, other)?;
    let x = if other.min().x >= old.max().x {
        Some(new.max().x - other.min().x)
    } else if other.max().x <= old.min().x {
        Some(new.min().x - other.max().x)
    } else {
        None
    };
    let y = if other.min().y >= old.max().y {
        Some(new.max().y - other.min().y)
    } else if other.max().y <= old.min().y {
        Some(new.min().y - other.max().y)
    } else {
        None
    };
    let zero = pg_geometry::Fixed::ZERO;
    Some(match (x, y) {
        (Some(dx), Some(dy)) if dy.abs() < dx.abs() => Vector2D::new(zero, dy),
        (Some(dx), _) => Vector2D::new(dx, zero),
        (_, Some(dy)) => Vector2D::new(zero, dy),
        _ => fallback,
    })
}

/// Resolve a static snapshot without assuming the committed index is current.
pub fn resolve_collisions(
    mut positions: BTreeMap<NodeId, Transform2D>,
    nodes: &Arena<Node>,
    instigators: &BTreeSet<NodeId>,
    options: CollisionOptions,
) -> BTreeMap<NodeId, Transform2D> {
    let mut index = SpatialIndex::new(256.);
    for (&id, t) in &positions {
        if let Some(node) = nodes.get(id) {
            index.upsert(
                id,
                WorldBounds {
                    rect: Rect::new(t.position, t.size),
                    revision: node.revision,
                },
            );
        }
    }
    let mut scene = CollisionDrag::build(nodes, positions, instigators.clone(), index, options);
    scene.propagate(Vector2D::ZERO);
    positions = scene.original;
    positions.extend(scene.changed);
    positions
}

/// Utility used by tests: expected push for two arbitrary transforms.
pub fn push_between(a: Transform2D, b: Transform2D) -> Option<Vector2D> {
    pg_geometry::separation(Rect::new(a.position, a.size), Rect::new(b.position, b.size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActorId, KindId, Revision};

    fn solve_map(
        xs: &[f64],
        count: usize,
        options: CollisionOptions,
    ) -> BTreeMap<NodeId, Transform2D> {
        let mut nodes = Arena::new();
        let mut positions = BTreeMap::new();
        for (i, x) in xs.iter().enumerate() {
            let id = NodeId::from_u128(i as u128 + 1);
            let t = Transform2D::at(*x, 0., 100., 100.);
            nodes.insert(
                id,
                Node::new(
                    KindId::from_u128(1),
                    t,
                    Revision::new(1, ActorId::from_u128(1)),
                ),
            );
            positions.insert(id, t);
        }
        let dragged = positions.keys().take(count).copied().collect();
        resolve_collisions(positions, &nodes, &dragged, options)
    }

    fn solve_raw(xs: &[f64], count: usize, options: CollisionOptions) -> Vec<f64> {
        solve_map(xs, count, options)
            .values()
            .map(|t| t.position.x.to_f64())
            .collect()
    }

    fn solve_with_options(xs: &[f64], count: usize, options: CollisionOptions) -> Vec<f64> {
        let result = solve_map(xs, count, options);
        for (id, t) in &result {
            for (other, u) in result.range(..id) {
                assert!(push_between(*t, *u).is_none(), "{id:?} overlaps {other:?}");
            }
        }
        result.values().map(|t| t.position.x.to_f64()).collect()
    }

    fn solve(xs: &[f64], count: usize) -> Vec<f64> {
        solve_with_options(xs, count, CollisionOptions::default())
    }

    #[test]
    fn none_strategy_allows_overlap() {
        let xs = [0., 90.];
        let result = solve_raw(&xs, 1, CollisionOptions::new(CollisionStrategy::None));
        assert_eq!(result, vec![0., 90.]);
    }

    #[test]
    fn block_strategy_stops_at_contact() {
        let xs = [0., 110.];
        let result = solve_raw(&xs, 1, CollisionOptions::new(CollisionStrategy::Block));
        assert_eq!(result, vec![0., 110.]);
    }

    #[test]
    fn block_strategy_keeps_dragged_node_in_place_on_collision() {
        let mut nodes = Arena::new();
        let mut positions = BTreeMap::new();
        let mut index = SpatialIndex::new(256.);
        let id = NodeId::from_u128;
        let rev = Revision::new(1, ActorId::from_u128(1));
        for (i, x) in [(1, 0.), (2, 150.)] {
            let t = Transform2D::at(x, 0., 100., 100.);
            nodes.insert(id(i), Node::new(KindId::from_u128(1), t, rev));
            positions.insert(id(i), t);
            index.upsert(
                id(i),
                WorldBounds {
                    rect: Rect::new(t.position, t.size),
                    revision: rev,
                },
            );
        }
        let mut scene = CollisionDrag::build(
            &nodes,
            positions,
            [id(1)].into(),
            index,
            CollisionOptions::new(CollisionStrategy::Block),
        );
        let moved = scene.advance(Vector2D::from_f64(200., 0.));
        assert!(
            moved
                .get(&id(1))
                .is_none_or(|t| t.position == crate::Point2D::from_f64(0., 0.)),
            "blocked node must not move"
        );
    }

    #[test]
    fn strategy_options_are_deserializable_with_defaults() {
        let options: CollisionOptions = serde_json::from_str("{}").expect("default options");
        assert_eq!(options.strategy, CollisionStrategy::Push);
        let blocked: CollisionOptions =
            serde_json::from_str(r#"{"strategy":"block"}"#).expect("block strategy");
        assert_eq!(blocked.strategy, CollisionStrategy::Block);
    }

    #[test]
    fn long_chain_reaches_last_node() {
        let mut xs: Vec<_> = (0..32).map(|i| 100. * i as f64 - 10.).collect();
        xs[0] = 0.;
        assert_eq!(solve(&xs, 1)[31], 3100.);
    }

    #[test]
    fn selected_nodes_stay_fixed_when_gap_is_too_small() {
        assert_eq!(&solve(&[0., 150., 90.], 2)[..2], &[0., 150.]);
    }

    #[test]
    fn dense_cluster_cannot_push_back_into_settled_nodes() {
        solve(&[0., 90., 110., 120., 150., 155., 161.], 1);
    }

    #[test]
    fn fast_sweep_preserves_order_in_a_row() {
        let mut nodes = Arena::new();
        let mut positions = BTreeMap::new();
        let mut index = SpatialIndex::new(256.);
        let id = NodeId::from_u128;
        let rev = Revision::new(1, ActorId::from_u128(1));
        for (i, x) in [(1, 0.), (4, 50.), (2, 75.), (3, 95.)] {
            let t = Transform2D::at(x, 0., 10., 10.);
            nodes.insert(id(i), Node::new(KindId::from_u128(1), t, rev));
            positions.insert(id(i), t);
            index.upsert(
                id(i),
                WorldBounds {
                    rect: Rect::new(t.position, t.size),
                    revision: rev,
                },
            );
        }
        let mut scene = CollisionDrag::build(
            &nodes,
            positions,
            [id(1)].into(),
            index,
            CollisionOptions::default(),
        );
        let moved = scene.advance(Vector2D::from_f64(150., 0.));
        for (i, x) in [(1, 150.), (4, 160.), (2, 170.), (3, 180.)] {
            assert_eq!(moved[&id(i)].position, crate::Point2D::from_f64(x, 0.));
        }
    }

    #[test]
    fn hidden_and_related_nodes_keep_their_positions() {
        let mut nodes = Arena::new();
        let mut positions = BTreeMap::new();
        let t = Transform2D::at(0., 0., 100., 100.);
        let id = NodeId::from_u128;
        for i in 1..=4 {
            let mut n = Node::new(
                KindId::from_u128(1),
                t,
                Revision::new(1, ActorId::from_u128(1)),
            );
            if i == 4 {
                n.flags = NodeFlags::HIDDEN;
            } else if i > 1 {
                n.parent = Some(id(i - 1));
            }
            nodes.insert(id(i), n);
            positions.insert(id(i), t);
        }
        assert_eq!(
            resolve_collisions(
                positions.clone(),
                &nodes,
                &[id(2)].into(),
                CollisionOptions::default()
            ),
            positions
        );
    }
}
