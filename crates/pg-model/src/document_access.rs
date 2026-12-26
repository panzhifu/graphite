use std::collections::BTreeMap;

use crate::{
    ActorId, Arena, AssetStore, ComponentStore, Document, Edge, Event, EventId, EventLog, Node,
    PolicySet, Principal, SpatialIndex,
};

impl Document {
    pub fn oplog(&self) -> &crate::OpLog {
        &self.oplog
    }

    pub fn state_version(&self) -> u64 {
        self.state.state_version()
    }

    pub fn frontiers(&self) -> &crate::Frontiers {
        self.oplog.frontiers()
    }

    pub fn version_vector(&self) -> &crate::VersionVector {
        self.oplog.version_vector()
    }

    pub fn principals(&self) -> &BTreeMap<u128, Principal> {
        &self.principals
    }

    pub fn policies(&self) -> &PolicySet {
        &self.policies
    }

    pub fn version(&self) -> &BTreeMap<u128, u64> {
        &self.version
    }

    pub fn text_buffers(&self) -> &BTreeMap<u128, crate::TextBuffer> {
        &self.text_buffers
    }

    pub fn lamport(&self) -> u64 {
        self.lamport
    }

    pub fn clock(&self) -> u64 {
        self.clock
    }

    pub(crate) fn set_nodes(&mut self, nodes: Arena<Node>) {
        self.invalidate_visibility();
        self.nodes = nodes;
    }

    pub(crate) fn set_edges(&mut self, edges: Arena<Edge>) {
        self.invalidate_visibility();
        self.edges = edges;
    }

    pub fn is_node_visible(&self, id: crate::NodeId) -> bool {
        self.nodes.get(id).is_some_and(|node| {
            !node.flags.contains(crate::NodeFlags::HIDDEN)
                && (!self.has_rules() || !self.visibility().hidden.contains(&id))
        })
    }

    pub fn is_edge_visible(&self, id: crate::EdgeId) -> bool {
        self.edges.get(id).is_some_and(|edge| {
            !edge.flags.contains(crate::EdgeFlags::HIDDEN)
                && (!self.has_rules()
                    || (self.is_node_visible(edge.source) && self.is_node_visible(edge.target)))
        })
    }

    pub(crate) fn set_components(&mut self, components: ComponentStore) {
        self.components = components;
    }

    pub(crate) fn set_assets(&mut self, assets: AssetStore) {
        self.assets = assets;
    }

    pub(crate) fn set_event_log(&mut self, event_log: EventLog) {
        self.event_log = event_log;
    }

    pub(crate) fn set_root_ids(&mut self, root_ids: Vec<crate::NodeId>) {
        self.root_ids = root_ids;
    }

    pub(crate) fn set_principals(&mut self, principals: BTreeMap<u128, Principal>) {
        self.principals = principals;
    }

    pub(crate) fn set_policies(&mut self, policies: PolicySet) {
        self.policies = policies;
    }

    pub(crate) fn set_version(&mut self, version: BTreeMap<u128, u64>) {
        self.version = version;
    }

    pub(crate) fn set_text_buffers(&mut self, buffers: BTreeMap<u128, crate::TextBuffer>) {
        self.text_buffers = buffers;
    }

    pub(crate) fn set_clocks(&mut self, lamport: u64, clock: u64) {
        self.lamport = lamport;
        self.clock = clock;
    }

    pub(crate) fn spatial_mut(&mut self) -> &mut SpatialIndex {
        &mut self.spatial
    }

    pub fn local_actor(&self) -> ActorId {
        self.local_actor.unwrap_or_else(|| ActorId::from_u128(0))
    }

    pub fn set_local_actor(&mut self, actor: ActorId) {
        if self.undo_manager.pending_recovery().is_some() {
            return;
        }
        self.local_actor = Some(actor);
        self.undo_manager.set_peer(actor);
    }

    pub(crate) fn lamport_mut_assign(&mut self, observed: u64) {
        self.lamport = self.lamport.max(observed);
    }

    pub fn has_event(&self, id: EventId) -> bool {
        self.event_log()
            .entries()
            .iter()
            .any(|event| event.id == id)
    }

    pub(crate) fn append_event(&mut self, event: Event) {
        self.event_log.append(event);
    }

    pub(crate) fn set_oplog(&mut self, oplog: crate::OpLog) {
        self.oplog = oplog;
    }

    /// Rebuild the transaction→event-range index from the event log after a
    /// snapshot load. Undo markers share their target transaction id, so this
    /// simply records the full span per transaction.
    pub(crate) fn rebuild_transaction_index(&mut self) {
        self.transaction_events.clear();
        for (index, event) in self.event_log.entries().iter().enumerate() {
            let key = event.transaction.get().as_u128();
            match self.transaction_events.get_mut(&key) {
                Some((_start, end)) => *end = index + 1,
                None => {
                    self.transaction_events.insert(key, (index, index + 1));
                }
            }
        }
    }

    /// Reorder the log by the total Lamport order and rebuild transaction
    /// index ranges. Called after merging remote events so every peer ends
    /// up with byte-identical logs.
    pub(crate) fn sort_event_log_global(&mut self) {
        use crate::SyncCursor;
        let mut entries = self.event_log.entries().to_vec();
        entries.sort_by_key(|event| SyncCursor::new(event.revision));
        self.event_log = EventLog::from_entries(entries);

        self.transaction_events.clear();
        for (index, event) in self.event_log.entries().iter().enumerate() {
            let key = event.transaction.get().as_u128();
            match self.transaction_events.get_mut(&key) {
                Some((_start, end)) => *end = index + 1,
                None => {
                    self.transaction_events.insert(key, (index, index + 1));
                }
            }
        }
    }
}
