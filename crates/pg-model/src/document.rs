use std::collections::BTreeMap;

use pg_geometry::Rect;
use serde::{Deserialize, Serialize};

use crate::{
    Action, ActorId, Arena, AssetStore, Attributes, ComponentStore, Conflict, DocumentId, Edge,
    Event, EventLog, KindId, Node, NodeId, PolicySet, Principal, ReadSet, ResolvedCommand,
    Revision, SpatialIndex, Transaction, TransactionId, abac::Decision, descendants,
    engine::CommittedEdit, is_ancestor,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub id: DocumentId,
    pub schema_version: u32,
    pub(crate) nodes: Arena<Node>,
    pub(crate) edges: Arena<Edge>,
    pub(crate) components: ComponentStore,
    pub(crate) assets: AssetStore,
    pub(crate) event_log: EventLog,
    pub(crate) root_ids: Vec<NodeId>,
    pub(crate) principals: BTreeMap<u128, Principal>,
    pub(crate) policies: PolicySet,
    pub(crate) spatial: SpatialIndex,
    pub(crate) version: BTreeMap<u128, u64>,
    pub(crate) transaction_events: BTreeMap<u128, (usize, usize)>,
    pub(crate) undone: Vec<TransactionId>,
    pub(crate) lamport: u64,
    pub(crate) clock: u64,
    pub(crate) local_actor: ActorId,
    pub(crate) text_buffers: std::collections::BTreeMap<u128, crate::TextBuffer>,
    #[serde(skip, default)]
    pub(crate) pending_edits: Vec<CommittedEdit>,
}

impl Document {
    pub fn new(id: DocumentId) -> Self {
        Self {
            id,
            schema_version: 1,
            nodes: Arena::new(),
            edges: Arena::new(),
            components: ComponentStore::new(),
            assets: AssetStore::new(),
            event_log: EventLog::new(),
            root_ids: Vec::new(),
            principals: BTreeMap::new(),
            policies: PolicySet::new(),
            spatial: SpatialIndex::new(256.0),
            version: BTreeMap::new(),
            transaction_events: BTreeMap::new(),
            undone: Vec::new(),
            lamport: 0,
            clock: 0,
            local_actor: ActorId::from_u128(0),
            text_buffers: std::collections::BTreeMap::new(),
            pending_edits: Vec::new(),
        }
    }

    pub fn register_principal(&mut self, principal: Principal) {
        self.principals
            .insert(principal.id.get().as_u128(), principal);
    }

    pub fn policies_mut(&mut self) -> &mut PolicySet {
        &mut self.policies
    }

    pub fn components_mut(&mut self) -> &mut ComponentStore {
        &mut self.components
    }

    pub fn components(&self) -> &ComponentStore {
        &self.components
    }

    pub fn assets_mut(&mut self) -> &mut AssetStore {
        &mut self.assets
    }

    pub fn assets(&self) -> &AssetStore {
        &self.assets
    }

    pub fn nodes(&self) -> &Arena<Node> {
        &self.nodes
    }

    pub fn edges(&self) -> &Arena<Edge> {
        &self.edges
    }

    pub fn roots(&self) -> &[NodeId] {
        &self.root_ids
    }

    pub fn spatial(&self) -> &SpatialIndex {
        &self.spatial
    }

    /// Temporarily move a node without touching the event log, history or
    /// version. Used for live drag previews: the final position is committed
    /// as a normal `SetTransform` command on pointer release.
    pub fn preview_transform(&mut self, id: NodeId, transform: crate::Transform2D) {
        if let Some(node) = self.nodes.get_mut(id) {
            node.transform = transform;
            self.refresh_subtree_bounds(id);
        }
    }

    pub fn event_log(&self) -> &EventLog {
        &self.event_log
    }

    /// Each applied command advances the clock. Undo truncates the event log
    /// without advancing the clock, so caches must also check the log length.
    pub fn change_count(&self) -> u64 {
        self.clock
    }

    pub fn version_of(&self, id: NodeId) -> u64 {
        self.version.get(&id.get().as_u128()).copied().unwrap_or(0)
    }

    pub fn revision_for(&mut self, actor: ActorId) -> Revision {
        self.lamport = self.lamport.saturating_add(1);
        Revision::new(self.lamport, actor)
    }

    /// Validate a transaction without mutating the document. Used by history
    /// adapters so a rejected transaction never enters the undo stack.
    pub fn check_transaction(&self, transaction: &Transaction) -> Result<(), Conflict> {
        if transaction.is_empty() {
            return Err(Conflict::Invalid {
                reason: "empty transaction".into(),
            });
        }

        let actor_id = transaction.actor.get().as_u128();
        let actor = self.principals.get(&actor_id).cloned().ok_or_else(|| {
            log::warn!(target: "pg_model::document", "unregistered principal {actor_id}");
            Conflict::Invalid {
                reason: "unregistered principal".into(),
            }
        })?;

        // A paste or split can reference nodes/edges created earlier in this
        // transaction. Validate against staged results before writing any event.
        let mut staged = (transaction.commands.len() > 1
            && transaction
                .commands
                .iter()
                .any(|cmd| cmd.payload.touches_wiring()))
        .then(|| self.clone());
        for command in &transaction.commands {
            let action = action_for(&command.payload);
            let resource = staged
                .as_ref()
                .unwrap_or(self)
                .resource_attributes(&command.payload)?;
            if self.policies.evaluate(&actor, &resource, action) == Decision::Deny {
                log::warn!(target: "pg_model::document", "permission denied for principal {} on {:?}", actor.id, action);
                return Err(Conflict::Invalid {
                    reason: "permission denied".into(),
                });
            }
            if let Some(doc) = &mut staged {
                doc.apply(&command.payload)?;
            } else if command.payload.touches_wiring() {
                self.check_wiring(&command.payload)?;
            }
            for read in &command.reads {
                if let ReadSet::Node {
                    id,
                    version: expected,
                } = read
                {
                    let actual = self.version_of(*id);
                    if *expected != actual {
                        return Err(Conflict::VersionMismatch {
                            id: *id,
                            expected: *expected,
                            actual,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    pub fn commit(&mut self, transaction: Transaction) -> Result<(), Conflict> {
        self.commit_collecting(transaction).map(|_| ())
    }

    /// Commit a transaction without queueing it for history integration.
    pub fn commit_silent(&mut self, transaction: Transaction) -> Result<(), Conflict> {
        self.commit_collecting_silent(transaction).map(|_| ())
    }

    /// Commit a transaction and queue it for history integration.
    pub fn commit_collecting(
        &mut self,
        transaction: Transaction,
    ) -> Result<Vec<crate::InverseOp>, Conflict> {
        let inverses = self.commit_collecting_silent(transaction.clone())?;
        self.pending_edits.push(CommittedEdit { transaction });
        Ok(inverses)
    }

    /// Commit a transaction and return the inverse operation of every applied
    /// command, in application order, without touching the history queue.
    pub fn commit_collecting_silent(
        &mut self,
        transaction: Transaction,
    ) -> Result<Vec<crate::InverseOp>, Conflict> {
        self.check_transaction(&transaction)?;

        for command in &transaction.commands {
            self.lamport = self.lamport.max(command.revision.lamport());
        }

        let start = self.event_log.len();
        let mut inverses = Vec::with_capacity(transaction.commands.len());
        for (sequence, command) in transaction.commands.iter().enumerate() {
            self.clock = self.clock.saturating_add(1);
            let inverse = self.apply(&command.payload)?;
            inverses.push(inverse.clone());
            let event = Event::from_command(command.clone(), sequence as u32, self.clock, inverse);
            self.event_log.append(event);
        }
        let end = self.event_log.len();
        self.transaction_events
            .insert(transaction.id.get().as_u128(), (start, end));
        self.undone.retain(|id| *id != transaction.id);
        Ok(inverses)
    }

    /// Re-apply a previously undone transaction through the normal commit
    /// path, restoring event-log bookkeeping and clearing the undone marker.
    pub fn redo_transaction(&mut self, transaction: &Transaction) -> Result<(), Conflict> {
        self.commit_silent(transaction.clone())
    }

    /// Take all transactions committed since the last drain.
    pub fn drain_pending_edits(&mut self) -> Vec<CommittedEdit> {
        std::mem::take(&mut self.pending_edits)
    }

    pub fn undo(&mut self, id: TransactionId) -> Result<(), Conflict> {
        let (start, end) = self
            .transaction_events
            .get(&id.get().as_u128())
            .copied()
            .ok_or(Conflict::MissingDependency { transaction: id })?;
        let entries = self.event_log.entries()[start..end].to_vec();

        for event in entries.iter().rev() {
            self.apply_inverse(&event.inverse);
        }
        self.event_log.truncate(start);
        for range in self.transaction_events.values_mut() {
            if range.0 >= end {
                *range = (
                    range.0.saturating_sub(end - start),
                    range.1.saturating_sub(end - start),
                );
            }
        }
        self.transaction_events.remove(&id.get().as_u128());
        self.undone.push(id);
        Ok(())
    }

    pub fn undo_last(&mut self) -> Result<TransactionId, Conflict> {
        let id = self
            .transaction_events
            .keys()
            .filter(|key| !self.undone.contains(&TransactionId::from_u128(**key)))
            .max_by_key(|key| self.transaction_events.get(*key).map(|range| range.1))
            .map(|key| TransactionId::from_u128(*key))
            .ok_or_else(|| Conflict::Invalid {
                reason: "nothing to undo".into(),
            })?;
        self.undo(id)?;
        Ok(id)
    }

    pub fn query_rect(&self, rect: Rect) -> Vec<NodeId> {
        self.spatial.query_rect(rect)
    }

    /// Find non-related, visible nodes strictly overlapping `bounds` and the
    /// minimal vector that pushes each of them out. Ancestors and descendants
    /// are excluded: their world bounds intentionally include this node.
    pub fn colliding_neighbors(
        &self,
        id: NodeId,
        bounds: Rect,
    ) -> Vec<(NodeId, pg_geometry::Vector2D)> {
        let mut result = Vec::new();
        for other in self.spatial.query_rect(bounds) {
            if other == id {
                continue;
            }
            let Some(node) = self.nodes.get(other) else {
                continue;
            };
            if node.flags.contains(crate::NodeFlags::HIDDEN) {
                continue;
            }
            // Exclude family: world bounds of a node include its ancestors.
            if self.is_ancestor(id, other) || self.is_ancestor(other, id) {
                continue;
            }
            let Some(other_bounds) = self.spatial.bounds_of(other) else {
                continue;
            };
            if let Some(delta) = pg_geometry::separation(bounds, other_bounds.rect) {
                result.push((other, delta));
            }
        }
        result
    }

    pub fn query_kind(&self, kind: KindId) -> Vec<NodeId> {
        let mut result: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(_, node)| node.kind == kind)
            .map(|(id, _)| NodeId::from_u128(*id))
            .collect();
        result.sort();
        result
    }

    pub fn query_descendants(&self, id: NodeId) -> Vec<NodeId> {
        descendants(id, &self.nodes)
    }

    pub fn query_ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut result = Vec::new();
        let mut current = id;
        while let Some(node) = self.nodes.get(current) {
            match node.parent {
                Some(parent) => {
                    result.push(parent);
                    current = parent;
                }
                None => break,
            }
        }
        result
    }

    pub fn query_component(
        &self,
        component: crate::ComponentId,
        filter: &Attributes,
    ) -> Vec<NodeId> {
        self.components.query(component, filter)
    }

    pub fn text_buffer(&self, node: NodeId) -> Option<&crate::TextBuffer> {
        self.text_buffers.get(&node.get().as_u128())
    }

    /// Computed port values of a node, if it has been executed.
    pub fn port_values(&self, node: NodeId) -> Option<&crate::PortValues> {
        self.nodes.get(node)?.port_values()
    }

    pub fn text_of(&self, node: NodeId) -> String {
        self.text_buffer(node)
            .map(|buffer| buffer.to_string())
            .unwrap_or_default()
    }

    pub fn is_ancestor(&self, ancestor: NodeId, id: NodeId) -> bool {
        is_ancestor(ancestor, id, &self.nodes)
    }

    pub fn can(&self, actor: &Principal, action: Action, id: NodeId) -> bool {
        match self.inherited_attributes(id) {
            Ok(attributes) => self.policies.evaluate(actor, &attributes, action) == Decision::Allow,
            Err(_) => false,
        }
    }
}

fn action_for(command: &ResolvedCommand) -> Action {
    match command {
        ResolvedCommand::AddNode { .. }
        | ResolvedCommand::AddEdge { .. }
        | ResolvedCommand::ConnectPorts { .. } => Action::Create,
        ResolvedCommand::RemoveNode { .. } | ResolvedCommand::RemoveEdge { .. } => Action::Delete,
        ResolvedCommand::SetAttribute { .. } => Action::Write,
        _ => Action::Write,
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new(DocumentId::new())
    }
}
