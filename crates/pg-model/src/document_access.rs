use std::collections::BTreeMap;

use crate::{
    ActorId, Arena, AssetStore, ComponentStore, Conflict, Document, Edge, Event, EventId, EventLog,
    Node, PolicySet, Principal, ResolvedCommand, SpatialIndex,
};

impl Document {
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
        self.nodes = nodes;
    }

    pub(crate) fn set_edges(&mut self, edges: Arena<Edge>) {
        self.edges = edges;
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
        self.local_actor
    }

    pub fn set_local_actor(&mut self, actor: ActorId) {
        self.local_actor = actor;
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

    /// Replay a resolved command without appending to the event log. Used by
    /// history adapters when redoing a previously undone operation.
    pub fn replay_forward(&mut self, command: &ResolvedCommand) -> Result<(), Conflict> {
        self.apply(command).map(|_| ())
    }

    /// Replay an inverse operation to undo a change.
    pub fn replay_inverse(&mut self, inverse: &crate::InverseOp) {
        self.apply_inverse(inverse);
    }

    pub(crate) fn apply_remote_payload(
        &mut self,
        payload: &ResolvedCommand,
    ) -> Result<crate::InverseOp, Conflict> {
        self.apply(payload)
    }

    pub(crate) fn append_event(&mut self, event: Event) {
        self.event_log.append(event);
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
