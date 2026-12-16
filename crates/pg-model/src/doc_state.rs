//! The visible document state — a projection of the OpLog.
//!
//! `DocState` owns the current graph (nodes/edges/components), text buffers,
//! the spatial index and per-node versions. It is deliberately free of any
//! history metadata: appending to the OpLog and projecting into DocState is
//! the single write path.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Arena, AssetStore, ComponentStore, Edge, Node, NodeId, SpatialIndex, TextBuffer};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocState {
    pub(crate) nodes: Arena<Node>,
    pub(crate) edges: Arena<Edge>,
    pub(crate) components: ComponentStore,
    pub(crate) assets: AssetStore,
    pub(crate) root_ids: Vec<NodeId>,
    pub(crate) spatial: SpatialIndex,
    pub(crate) version: BTreeMap<u128, u64>,
    pub(crate) text_buffers: BTreeMap<u128, TextBuffer>,
    #[serde(skip)]
    pub(crate) folded_branches: crate::mindmap::FoldedBranches,
    /// Advances on every applied operation; used for cheap change detection.
    pub(crate) state_version: u64,
}

impl Default for DocState {
    fn default() -> Self {
        Self::new()
    }
}

impl DocState {
    pub fn new() -> Self {
        Self {
            nodes: Arena::new(),
            edges: Arena::new(),
            components: ComponentStore::new(),
            assets: AssetStore::new(),
            root_ids: Vec::new(),
            spatial: SpatialIndex::new(256.0),
            version: BTreeMap::new(),
            text_buffers: BTreeMap::new(),
            folded_branches: Default::default(),
            state_version: 0,
        }
    }

    pub fn state_version(&self) -> u64 {
        self.state_version
    }

    pub fn bump_state_version(&mut self) {
        self.state_version = self.state_version.saturating_add(1);
    }

    pub fn rebuild_spatial(&mut self) {
        self.spatial = SpatialIndex::new(256.0);
        let ids: Vec<NodeId> = self
            .nodes
            .iter()
            .map(|(id, _)| NodeId::from_u128(*id))
            .collect();
        for id in ids {
            if let Some(bounds) = crate::compute_world_bounds(id, &self.nodes) {
                self.spatial.upsert(id, bounds);
            }
        }
    }
}
