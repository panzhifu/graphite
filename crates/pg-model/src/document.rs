use std::collections::BTreeMap;

use pg_geometry::Rect;
use serde::{Deserialize, Serialize};

use crate::{
    Action, ActorId, Arena, AssetStore, Attributes, ComponentStore, Conflict, DocumentId, Edge,
    Event, EventLog, KindId, Node, NodeId, PolicySet, Principal, ReadSet, ResolvedCommand,
    Revision, SpatialIndex, Transaction, abac::Decision, descendants, engine::CommittedEdit,
    is_ancestor,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub id: DocumentId,
    pub schema_version: u32,
    /// Visible state; a projection of `oplog`. Document derefs to this so all
    /// existing `document.nodes()` / `.edges()` call sites stay unchanged.
    pub(crate) state: crate::DocState,
    /// Append-only causal history — the source of truth.
    pub(crate) oplog: crate::OpLog,
    pub(crate) event_log: EventLog,
    pub(crate) principals: BTreeMap<u128, Principal>,
    pub(crate) policies: PolicySet,
    pub(crate) transaction_events: BTreeMap<u128, (usize, usize)>,
    pub(crate) lamport: u64,
    pub(crate) clock: u64,
    pub(crate) local_actor: Option<ActorId>,
    /// Local, per-peer undo stack. Remote ops never enter this stack.
    pub(crate) undo_manager: crate::UndoManager,
    #[serde(skip, default)]
    pub(crate) pending_edits: Vec<CommittedEdit>,
    /// Remote events deferred until their causal dependencies arrive.
    #[serde(skip, default)]
    pub(crate) pending_remote: BTreeMap<crate::EventId, crate::sync::PendingRemote>,
}

impl std::ops::Deref for Document {
    type Target = crate::DocState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl std::ops::DerefMut for Document {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}

impl Document {
    pub fn new(id: DocumentId) -> Self {
        Self {
            id,
            schema_version: 1,
            state: crate::DocState::new(),
            oplog: crate::OpLog::new(),
            event_log: EventLog::new(),
            principals: BTreeMap::new(),
            policies: PolicySet::new(),
            transaction_events: BTreeMap::new(),
            lamport: 0,
            clock: 0,
            local_actor: None,
            undo_manager: crate::UndoManager::new(ActorId::from_u128(0)),
            pending_edits: Vec::new(),
            pending_remote: BTreeMap::new(),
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

    /// Local commands and compensating history markers advance the clock.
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
        self.validate_transaction(transaction).map(|_| ())
    }

    fn validate_transaction(&self, transaction: &Transaction) -> Result<Vec<usize>, Conflict> {
        self.undo_manager.check_available()?;
        let mut unchanged = Vec::new();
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
            && transaction.commands.iter().any(|cmd| {
                cmd.payload.touches_wiring()
                    || matches!(
                        cmd.payload,
                        ResolvedCommand::SetNodeContent { .. }
                            | ResolvedCommand::SetNodeTags { .. }
                    )
            }))
        .then(|| self.clone());
        for (index, command) in transaction.commands.iter().enumerate() {
            if command.actor != transaction.actor || command.revision.peer() != transaction.actor {
                return Err(Conflict::Invalid {
                    reason: "command does not belong to transaction".into(),
                });
            }
            if matches!(
                command.payload,
                ResolvedCommand::UndoTransaction { .. } | ResolvedCommand::RedoTransaction { .. }
            ) {
                return Err(Conflict::Invalid {
                    reason: "history markers require the history API".into(),
                });
            }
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
            if let ResolvedCommand::SetNodeContent {
                id,
                content,
                expected_version,
            } = &command.payload
            {
                let actual = self.version_of(*id);
                if actual != *expected_version {
                    return Err(Conflict::VersionMismatch {
                        id: *id,
                        expected: *expected_version,
                        actual,
                    });
                }
                let node = staged
                    .as_ref()
                    .unwrap_or(self)
                    .nodes
                    .get(*id)
                    .ok_or_else(|| Conflict::Invalid {
                        reason: "missing node".into(),
                    })?;
                if node.content == *content {
                    unchanged.push(index);
                    continue;
                }
                if command.revision <= node.revision {
                    return Err(Conflict::Invalid {
                        reason: "stale content revision".into(),
                    });
                }
            }
            if let Some(doc) = &mut staged {
                doc.apply(&command.payload, command.revision)?;
            } else if command.payload.touches_wiring() {
                self.check_wiring(&command.payload)?;
            }
        }
        Ok(unchanged)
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
        self.commit_with_history_owner(transaction.actor, transaction, true)
    }

    /// Commit a transaction and return the inverse operation of every applied
    /// command, in application order, without touching the history queue.
    pub fn commit_collecting_silent(
        &mut self,
        transaction: Transaction,
    ) -> Result<Vec<crate::InverseOp>, Conflict> {
        self.commit_with_history_owner(transaction.actor, transaction, false)
    }

    /// The host has approved this specific agent edit on the local canvas.
    /// Only history ownership changes. Authorization and events use the author.
    pub fn commit_approved_agent_silent(
        &mut self,
        approver: ActorId,
        transaction: Transaction,
    ) -> Result<(), Conflict> {
        if self.local_actor != Some(approver)
            || transaction.actor == approver
            || !self
                .principals
                .get(&transaction.actor.get().as_u128())
                .is_some_and(|author| author.kind == crate::PrincipalKind::Agent)
        {
            return Err(Conflict::Invalid {
                reason: "agent edit requires approval by the local actor".into(),
            });
        }
        self.commit_with_history_owner(approver, transaction, false)
            .map(|_| ())
    }

    fn commit_with_history_owner(
        &mut self,
        history_owner: ActorId,
        mut transaction: Transaction,
        queue: bool,
    ) -> Result<Vec<crate::InverseOp>, Conflict> {
        let unchanged = self.validate_transaction(&transaction)?;
        if !unchanged.is_empty() {
            let mut index = 0;
            transaction.commands.retain(|_| {
                let keep = unchanged.binary_search(&index).is_err();
                index += 1;
                keep
            });
            if transaction.is_empty() {
                return Ok(Vec::new());
            }
        }

        for command in &transaction.commands {
            self.lamport = self.lamport.max(command.revision.lamport());
        }

        let start = self.event_log.len();
        let mut inverses = Vec::with_capacity(transaction.commands.len());
        let mut undo_op_ids = Vec::with_capacity(transaction.commands.len());
        for (sequence, command) in transaction.commands.iter().enumerate() {
            self.clock = self.clock.saturating_add(1);
            // Capture causal parents *before* appending this op.
            let deps = self.oplog.frontiers().clone();
            let inverse = self.apply(&command.payload, command.revision)?;
            inverses.push(inverse.clone());
            let op_id = crate::OpId::from_revision(command.revision);
            undo_op_ids.push(op_id);
            // OpLog is the source of truth; EventLog is a compatibility view.
            self.oplog.append(crate::OpEntry::from_revision(
                command.revision,
                deps,
                command.payload.clone(),
            ));
            self.state.bump_state_version();
            // Commands assembled separately may still carry their original ids.
            // The enclosing transaction defines the history unit on every peer.
            let mut event =
                Event::from_command(command.clone(), sequence as u32, self.clock, inverse);
            event.transaction = transaction.id;
            self.event_log.append(event);
        }
        let end = self.event_log.len();
        self.transaction_events
            .entry(transaction.id.get().as_u128())
            .and_modify(|range| range.1 = end)
            .or_insert((start, end));
        // Standalone callers may commit before assigning a peer. Remote
        // replay never passes through this path.
        if self.local_actor.is_none() {
            self.set_local_actor(transaction.actor);
        }
        if history_owner == self.local_actor() {
            self.undo_manager.push(crate::UndoEntry::new(
                transaction.id,
                undo_op_ids,
                inverses.clone(),
            ));
        } else {
            self.undo_manager.external_epoch += 1;
        }
        if queue {
            self.pending_edits.push(CommittedEdit { transaction });
        }
        Ok(inverses)
    }

    /// Take all transactions committed since the last drain.
    pub fn drain_pending_edits(&mut self) -> Vec<CommittedEdit> {
        std::mem::take(&mut self.pending_edits)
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
            if !self.is_node_visible(other) {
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

pub(crate) fn action_for(command: &ResolvedCommand) -> Action {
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
