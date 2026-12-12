//! Deterministic R-tree for two-dimensional rectangles.
//!
//! Uses a fixed fan-out and stable split/order rules so that the same set of
//! insertions always produces byte-identical trees. Every geometric value is
//! `Fixed`, so all comparisons are exact and reproducible.

use pg_geometry::{Fixed, Point2D, Rect};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct REntry<T> {
    pub mbr: Rect,
    pub value: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RNode<T> {
    Leaf(Vec<REntry<T>>),
    Branch { mbr: Rect, children: Vec<RNode<T>> },
}

impl<T> RNode<T>
where
    T: Clone + Ord,
{
    pub fn mbr(&self) -> Rect {
        match self {
            Self::Leaf(entries) => union_all(entries.iter().map(|entry| entry.mbr)),
            Self::Branch { mbr, .. } => *mbr,
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Leaf(entries) => entries.is_empty(),
            Self::Branch { children, .. } => children.is_empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RTree<T> {
    root: Option<RNode<T>>,
    max_entries: usize,
    min_entries: usize,
    len: usize,
}

impl<T> Default for RTree<T>
where
    T: Clone + Ord,
{
    fn default() -> Self {
        Self::new(8)
    }
}

impl<T> RTree<T>
where
    T: Clone + Ord,
{
    pub fn new(max_entries: usize) -> Self {
        assert!(max_entries >= 2, "R-tree fan-out must be at least 2");
        Self {
            root: None,
            max_entries,
            min_entries: max_entries / 2,
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    pub fn root(&self) -> Option<&RNode<T>> {
        self.root.as_ref()
    }

    pub fn insert(&mut self, mbr: Rect, value: T) {
        let entry = REntry { mbr, value };
        let overflow = match self.root.as_mut() {
            Some(root) => insert_into(root, entry, self.max_entries),
            None => {
                self.root = Some(RNode::Leaf(vec![entry]));
                None
            }
        };
        if let Some(sibling) = overflow {
            let old = self.root.take().expect("root exists after insertion");
            let mbr = union_all([old.mbr(), sibling.mbr()]);
            self.root = Some(RNode::Branch {
                mbr,
                children: vec![old, sibling],
            });
        }
        self.len += 1;
    }

    pub fn remove(&mut self, value: &T) -> bool {
        let Some(root) = self.root.as_mut() else {
            return false;
        };
        if !remove_from(root, value) {
            return false;
        }
        self.len = self.len.saturating_sub(1);

        if let Some(RNode::Branch { children, .. }) = self.root.as_ref()
            && children.len() == 1
        {
            let child = match self.root.take() {
                Some(RNode::Branch { mut children, .. }) => children.pop(),
                _ => None,
            };
            self.root = child;
        }
        if self.root.as_ref().is_some_and(RNode::is_empty) {
            self.root = None;
        }
        true
    }

    pub fn query_rect(&self, rect: Rect) -> Vec<T> {
        let mut result = Vec::new();
        if let Some(root) = self.root.as_ref() {
            query_node(root, rect, &mut result);
        }
        result.sort();
        result.dedup();
        result
    }

    pub fn query_point(&self, point: Point2D) -> Vec<T> {
        self.query_rect(Rect::new(point, pg_geometry::Size2D::ZERO))
    }

    /// Nearest entries to `point`, ordered by minimum squared distance from the
    /// point to each entry's MBR, then by value for deterministic ties.
    pub fn nearest(&self, point: Point2D, limit: usize) -> Vec<T> {
        if limit == 0 {
            return Vec::new();
        }
        let mut entries = Vec::new();
        if let Some(root) = self.root.as_ref() {
            collect_entries(root, &mut entries);
        }
        entries.sort_by(|left, right| {
            distance_squared(point, left.mbr)
                .cmp(&distance_squared(point, right.mbr))
                .then_with(|| left.value.cmp(&right.value))
        });
        entries
            .into_iter()
            .take(limit)
            .map(|entry| entry.value)
            .collect()
    }

    pub fn min_entries(&self) -> usize {
        self.min_entries
    }
}

fn insert_into<T>(node: &mut RNode<T>, entry: REntry<T>, max_entries: usize) -> Option<RNode<T>>
where
    T: Clone + Ord,
{
    match node {
        RNode::Leaf(entries) => {
            entries.push(entry);
            if entries.len() > max_entries {
                let mut sorted = std::mem::take(entries);
                sort_entries(&mut sorted);
                let right = sorted.split_off(sorted.len() / 2);
                *entries = sorted;
                Some(RNode::Leaf(right))
            } else {
                None
            }
        }
        RNode::Branch { mbr, children } => {
            let index = choose_child(children, entry.mbr);
            let overflow = insert_into(&mut children[index], entry, max_entries);
            if let Some(sibling) = overflow {
                children.push(sibling);
            }
            *mbr = union_all(children.iter().map(RNode::mbr));
            if children.len() > max_entries {
                let mut sorted = std::mem::take(children);
                sort_nodes(&mut sorted);
                let right = sorted.split_off(sorted.len() / 2);
                *children = sorted;
                Some(RNode::Branch {
                    mbr: union_all(right.iter().map(RNode::mbr)),
                    children: right,
                })
            } else {
                None
            }
        }
    }
}

fn remove_from<T>(node: &mut RNode<T>, value: &T) -> bool
where
    T: Clone + Ord,
{
    match node {
        RNode::Leaf(entries) => {
            let before = entries.len();
            entries.retain(|entry| &entry.value != value);
            entries.len() != before
        }
        RNode::Branch { mbr, children } => {
            let mut found = false;
            for child in children.iter_mut() {
                if remove_from(child, value) {
                    found = true;
                    break;
                }
            }
            if found {
                children.retain(|child| !child.is_empty());
                *mbr = union_all(children.iter().map(RNode::mbr));
            }
            found
        }
    }
}

fn query_node<T>(node: &RNode<T>, rect: Rect, out: &mut Vec<T>)
where
    T: Clone + Ord,
{
    match node {
        RNode::Leaf(entries) => {
            for entry in entries {
                if entry.mbr.intersects(rect) {
                    out.push(entry.value.clone());
                }
            }
        }
        RNode::Branch { mbr, children } => {
            if mbr.intersects(rect) {
                for child in children {
                    query_node(child, rect, out);
                }
            }
        }
    }
}

fn collect_entries<T>(node: &RNode<T>, out: &mut Vec<REntry<T>>)
where
    T: Clone + Ord,
{
    match node {
        RNode::Leaf(entries) => out.extend(entries.iter().cloned()),
        RNode::Branch { children, .. } => {
            for child in children {
                collect_entries(child, out);
            }
        }
    }
}

fn choose_child<T>(children: &[RNode<T>], rect: Rect) -> usize
where
    T: Clone + Ord,
{
    let mut best = 0usize;
    let mut best_delta = area_increase(children[0].mbr(), rect);
    for (index, child) in children.iter().enumerate().skip(1) {
        let delta = area_increase(child.mbr(), rect);
        if delta < best_delta {
            best = index;
            best_delta = delta;
        }
    }
    best
}

fn area_increase(mbr: Rect, rect: Rect) -> Fixed {
    let merged = mbr.union(rect);
    merged.size.area() - mbr.size.area()
}

fn union_all<I>(rects: I) -> Rect
where
    I: IntoIterator<Item = Rect>,
{
    let mut iter = rects.into_iter();
    let Some(first) = iter.next() else {
        return Rect::ZERO;
    };
    iter.fold(first, Rect::union)
}

fn sort_entries<T>(entries: &mut [REntry<T>])
where
    T: Clone + Ord,
{
    entries.sort_by(|left, right| {
        left.mbr
            .origin
            .x
            .cmp(&right.mbr.origin.x)
            .then_with(|| left.mbr.origin.y.cmp(&right.mbr.origin.y))
            .then_with(|| left.value.cmp(&right.value))
    });
}

fn sort_nodes<T>(nodes: &mut [RNode<T>])
where
    T: Clone + Ord,
{
    nodes.sort_by(|left, right| {
        let left = left.mbr();
        let right = right.mbr();
        left.origin
            .x
            .cmp(&right.origin.x)
            .then_with(|| left.origin.y.cmp(&right.origin.y))
    });
}

fn distance_squared(point: Point2D, rect: Rect) -> Fixed {
    let min = rect.min();
    let max = rect.max();
    let clamped = Point2D::new(point.x.clamp(min.x, max.x), point.y.clamp(min.y, max.y));
    point.distance_squared_to(clamped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_geometry::Size2D;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(Point2D::from_f64(x, y), Size2D::from_f64(w, h))
    }

    #[test]
    fn inserts_and_queries_across_splits() {
        let mut tree = RTree::new(4);
        for index in 0..64 {
            let x = (index % 8) as f64 * 10.0;
            let y = (index / 8) as f64 * 10.0;
            tree.insert(rect(x, y, 5.0, 5.0), index as u64);
        }
        assert_eq!(tree.len(), 64);
        assert!(
            tree.root()
                .is_some_and(|root| matches!(root, RNode::Branch { .. }))
        );

        let result = tree.query_rect(rect(28.0, 28.0, 5.0, 5.0));
        assert_eq!(result, vec![27]);
    }

    #[test]
    fn removes_entries_and_returns_false_for_missing() {
        let mut tree = RTree::new(4);
        for index in 0..20u64 {
            tree.insert(rect(index as f64, 0.0, 1.0, 1.0), index);
        }
        assert!(tree.remove(&5));
        assert!(!tree.remove(&5));
        assert_eq!(tree.len(), 19);
        assert!(!tree.query_rect(rect(5.0, 0.0, 1.0, 1.0)).contains(&5));
    }

    #[test]
    fn query_point_uses_intersection_semantics() {
        let mut tree = RTree::new(4);
        tree.insert(rect(10.0, 10.0, 10.0, 10.0), 1u64);
        tree.insert(rect(30.0, 30.0, 10.0, 10.0), 2u64);
        let result = tree.query_point(Point2D::from_f64(15.0, 15.0));
        assert_eq!(result, vec![1]);
    }

    #[test]
    fn nearest_orders_by_minimum_distance() {
        let mut tree = RTree::new(4);
        tree.insert(rect(10.0, 10.0, 1.0, 1.0), 1u64);
        tree.insert(rect(20.0, 20.0, 1.0, 1.0), 2u64);
        let result = tree.nearest(Point2D::from_f64(0.0, 0.0), 2);
        assert_eq!(result, vec![1, 2]);
    }

    #[test]
    fn identical_insertion_order_is_byte_identical() {
        let build = || {
            let mut tree = RTree::new(4);
            for index in 0..30u64 {
                tree.insert(
                    rect(index as f64 * 2.0, index as f64 % 7.0, 3.0, 3.0),
                    index,
                );
            }
            tree
        };
        assert_eq!(build(), build());
    }

    #[test]
    fn serde_round_trip_preserves_tree() {
        let mut tree = RTree::new(4);
        for index in 0..24u64 {
            tree.insert(rect(index as f64, index as f64, 2.0, 2.0), index);
        }
        let bytes = bincode::serialize(&tree).unwrap();
        let restored: RTree<u64> = bincode::deserialize(&bytes).unwrap();
        assert_eq!(tree, restored);
    }
}
