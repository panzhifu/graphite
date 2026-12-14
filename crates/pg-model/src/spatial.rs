use std::collections::BTreeMap;

use pg_geometry::{Fixed, Point2D, Rect, Size2D};
use serde::{Deserialize, Serialize};

use crate::{NodeId, RTree, WorldBounds};

type CellKey = (i64, i64);
type CellMap = BTreeMap<CellKey, RTree<NodeId>>;
type CellKeysById = BTreeMap<u128, Vec<CellKey>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpatialIndex {
    cell_size: Fixed,
    #[serde(with = "cell_map")]
    cells: CellMap,
    #[serde(with = "u128_map")]
    bounds: BTreeMap<u128, WorldBounds>,
    #[serde(with = "u128_vec_map")]
    cell_keys: CellKeysById,
}

/// JSON object keys must be strings; tuple and integer keys need explicit
/// array encoding.
mod cell_map {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S>(cells: &CellMap, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&CellKey, &RTree<NodeId>)> = cells.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<CellMap, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries: Vec<(CellKey, RTree<NodeId>)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

mod u128_map {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S>(
        values: &BTreeMap<u128, WorldBounds>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&u128, &WorldBounds)> = values.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<u128, WorldBounds>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries: Vec<(u128, WorldBounds)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

mod u128_vec_map {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S>(values: &CellKeysById, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&u128, &Vec<CellKey>)> = values.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<CellKeysById, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries: Vec<(u128, Vec<CellKey>)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

impl SpatialIndex {
    pub fn new(cell_size: f64) -> Self {
        Self {
            cell_size: Fixed::from_f64(cell_size),
            cells: BTreeMap::new(),
            bounds: BTreeMap::new(),
            cell_keys: BTreeMap::new(),
        }
    }

    pub fn upsert(&mut self, id: NodeId, bounds: WorldBounds) {
        self.remove(id);
        let key = id.get().as_u128();
        let occupied = cells_for(bounds.rect, self.cell_size);
        for cell in &occupied {
            self.cells
                .entry(*cell)
                .or_insert_with(|| RTree::new(8))
                .insert(bounds.rect, id);
        }
        self.cell_keys.insert(key, occupied);
        self.bounds.insert(key, bounds);
    }

    pub fn remove(&mut self, id: NodeId) {
        let key = id.get().as_u128();
        let Some(cells) = self.cell_keys.remove(&key) else {
            return;
        };
        for cell in cells {
            if let Some(tree) = self.cells.get_mut(&cell) {
                tree.remove(&id);
                if tree.is_empty() {
                    self.cells.remove(&cell);
                }
            }
        }
        self.bounds.remove(&key);
    }

    pub fn query_rect(&self, rect: Rect) -> Vec<NodeId> {
        // Long diagonal sweeps can span millions of empty cells.
        if self.cell_size > Fixed::ZERO {
            let span = |length: Fixed| i128::from(length.raw() / self.cell_size.raw()) + 2;
            if span(rect.size.width) * span(rect.size.height) > self.len().max(64) as i128 {
                return self
                    .bounds
                    .iter()
                    .filter(|(_, b)| b.rect.intersects(rect))
                    .map(|(&key, _)| NodeId::from_u128(key))
                    .collect();
            }
        }
        let mut result = std::collections::BTreeSet::new();
        for cell in cells_for(rect, self.cell_size) {
            if let Some(tree) = self.cells.get(&cell) {
                result.extend(tree.query_rect(rect));
            }
        }
        result.into_iter().collect()
    }

    pub fn query_point(&self, point: Point2D) -> Vec<NodeId> {
        self.query_rect(Rect::new(point, Size2D::ZERO))
    }

    /// Nearest nodes to a point, using the per-cell R-trees.
    pub fn nearest(&self, point: Point2D, limit: usize) -> Vec<NodeId> {
        if limit == 0 || self.cell_size.is_zero() {
            return Vec::new();
        }
        let cell = (
            point.x.raw().div_euclid(self.cell_size.raw()),
            point.y.raw().div_euclid(self.cell_size.raw()),
        );
        let mut result = self
            .cells
            .get(&cell)
            .map(|tree| tree.nearest(point, limit))
            .unwrap_or_default();
        if result.len() < limit {
            // Fill from neighbouring cells when the local cell is sparse.
            let mut candidates: Vec<(Fixed, NodeId)> = Vec::new();
            for (key, tree) in &self.cells {
                if key == &cell {
                    continue;
                }
                for id in tree.nearest(point, limit) {
                    if let Some(bounds) = self.bounds.get(&id.get().as_u128()) {
                        candidates.push((point.distance_squared_to(bounds.rect.center()), id));
                    }
                }
            }
            candidates
                .sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
            for (_, id) in candidates {
                if result.len() >= limit {
                    break;
                }
                if !result.contains(&id) {
                    result.push(id);
                }
            }
        }
        result
    }

    pub fn bounds_of(&self, id: NodeId) -> Option<&WorldBounds> {
        self.bounds.get(&id.get().as_u128())
    }

    pub fn len(&self) -> usize {
        self.bounds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bounds.is_empty()
    }
}

fn cells_for(rect: Rect, cell_size: Fixed) -> Vec<(i64, i64)> {
    if cell_size.is_zero() {
        return vec![(0, 0)];
    }
    let min = rect.min();
    let max = rect.max();
    let x_start = min.x.raw().div_euclid(cell_size.raw());
    let x_end = max.x.raw().div_euclid(cell_size.raw());
    let y_start = min.y.raw().div_euclid(cell_size.raw());
    let y_end = max.y.raw().div_euclid(cell_size.raw());
    let mut cells = Vec::new();
    for x in x_start..=x_end {
        for y in y_start..=y_end {
            cells.push((x, y));
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActorId, Revision};

    fn bounds(x: f64, y: f64, w: f64, h: f64) -> WorldBounds {
        WorldBounds {
            rect: Rect::new(Point2D::from_f64(x, y), pg_geometry::Size2D::from_f64(w, h)),
            revision: Revision::new(1, ActorId::from_u128(1)),
        }
    }

    #[test]
    fn query_rect_returns_intersecting_nodes() {
        let mut index = SpatialIndex::new(100.0);
        let a = NodeId::from_u128(1);
        let b = NodeId::from_u128(2);
        index.upsert(a, bounds(10.0, 10.0, 20.0, 20.0));
        index.upsert(b, bounds(500.0, 500.0, 20.0, 20.0));

        let result = index.query_rect(Rect::new(
            Point2D::from_f64(0.0, 0.0),
            pg_geometry::Size2D::from_f64(50.0, 50.0),
        ));
        assert_eq!(result, vec![a]);
    }

    #[test]
    fn update_moves_node_between_cells() {
        let mut index = SpatialIndex::new(100.0);
        let node = NodeId::from_u128(1);
        index.upsert(node, bounds(10.0, 10.0, 20.0, 20.0));
        index.upsert(node, bounds(500.0, 500.0, 20.0, 20.0));
        assert!(
            index
                .query_rect(Rect::new(
                    Point2D::from_f64(0.0, 0.0),
                    pg_geometry::Size2D::from_f64(50.0, 50.0),
                ))
                .is_empty()
        );
    }

    #[test]
    fn many_nodes_in_one_cell_are_indexed_by_rtree() {
        let mut index = SpatialIndex::new(1000.0);
        let ids: Vec<NodeId> = (1..=128u128).map(NodeId::from_u128).collect();
        for (offset, id) in ids.iter().enumerate() {
            let x = (offset % 16) as f64 * 10.0;
            let y = (offset / 16) as f64 * 10.0;
            index.upsert(*id, bounds(x, y, 5.0, 5.0));
        }
        assert_eq!(index.len(), 128);

        let result = index.query_rect(Rect::new(
            Point2D::from_f64(122.0, 21.0),
            Size2D::from_f64(2.0, 2.0),
        ));
        assert_eq!(result, vec![NodeId::from_u128(45)]);
    }

    #[test]
    fn remove_cleans_up_cell_and_rtrees() {
        let mut index = SpatialIndex::new(100.0);
        let node = NodeId::from_u128(1);
        index.upsert(node, bounds(10.0, 10.0, 20.0, 20.0));
        index.remove(node);
        assert!(index.is_empty());
        assert!(index.cells.is_empty());
    }

    #[test]
    fn nearest_returns_closest_nodes() {
        let mut index = SpatialIndex::new(1000.0);
        index.upsert(NodeId::from_u128(1), bounds(10.0, 10.0, 1.0, 1.0));
        index.upsert(NodeId::from_u128(2), bounds(30.0, 30.0, 1.0, 1.0));
        let result = index.nearest(Point2D::from_f64(0.0, 0.0), 2);
        assert_eq!(result, vec![NodeId::from_u128(1), NodeId::from_u128(2)]);
    }

    #[test]
    fn serde_round_trip_preserves_index() {
        let mut index = SpatialIndex::new(100.0);
        index.upsert(NodeId::from_u128(1), bounds(10.0, 10.0, 20.0, 20.0));
        index.upsert(NodeId::from_u128(2), bounds(500.0, 500.0, 20.0, 20.0));
        let bytes = bincode::serialize(&index).unwrap();
        let restored: SpatialIndex = bincode::deserialize(&bytes).unwrap();
        assert_eq!(index, restored);
    }

    #[test]
    fn sparse_sweep_filters_far_nodes_in_id_order() {
        let mut index = SpatialIndex::new(256.);
        for (i, x) in [(3, 0.), (2, 1e8), (1, -1e6)] {
            index.upsert(NodeId::from_u128(i), bounds(x, 0., 10., 10.));
        }
        assert_eq!(
            index.query_rect(bounds(-1e6, -1e6, 2e6, 2e6).rect),
            vec![NodeId::from_u128(1), NodeId::from_u128(3)]
        );
    }
}
