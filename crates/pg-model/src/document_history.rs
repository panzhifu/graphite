use crate::{
    Conflict, Document, Event, InverseOp, OpEntry, OpId, ResolvedCommand, Revision, Transaction,
    TransactionId,
};

impl Document {
    // A redo can fail after some commands (e.g. a remote edit reused a node).
    // Keep both the visible state and the history cursor unchanged on failure.
    pub(crate) fn replay_commands(
        &mut self,
        payloads: &[ResolvedCommand],
        revision: Revision,
    ) -> Result<Vec<InverseOp>, Conflict> {
        let before = self.state.clone();
        let result = payloads
            .iter()
            .map(|payload| self.apply(payload, revision))
            .collect::<Result<_, _>>();
        if result.is_err() {
            self.state = before;
        }
        result
    }

    pub(crate) fn apply_inverse(&mut self, inverse: &crate::event::InverseOp, revision: Revision) {
        self.invalidate_visibility();
        match inverse {
            InverseOp::None => {}
            InverseOp::RemoveNode(id) => self.remove_node_cascade(*id),
            InverseOp::RestoreNode {
                id,
                node,
                index_in_parent,
                descendants,
                edges,
                components,
                text_buffers,
            } => {
                self.nodes.insert(*id, node.as_ref().clone());
                match node.parent {
                    Some(parent) => {
                        if let Some(parent_node) = self.nodes.get_mut(parent) {
                            let index = (*index_in_parent).min(parent_node.children.len());
                            parent_node.children.insert(index, *id);
                        }
                    }
                    None => {
                        let index = (*index_in_parent).min(self.root_ids.len());
                        self.root_ids.insert(index, *id);
                    }
                }
                self.version.insert(id.get().as_u128(), 1);
                for (child_id, child_node) in descendants {
                    self.nodes.insert(*child_id, child_node.clone());
                    self.version.insert(child_id.get().as_u128(), 1);
                }
                for (child_id, _) in descendants {
                    self.refresh_bounds(*child_id);
                }
                for (edge_id, edge) in edges {
                    self.edges.insert(*edge_id, edge.clone());
                }
                for (node_id, component, values) in components {
                    if let Err(error) = self.components.set(*node_id, *component, values.clone()) {
                        log::warn!(target: "pg_model", "restore component failed: {error}");
                    }
                }
                for (node_id, buffer) in text_buffers {
                    self.text_buffers
                        .insert(node_id.get().as_u128(), buffer.clone());
                }
                self.refresh_bounds(*id);
            }
            InverseOp::RestoreSize {
                id,
                transform,
                mode,
            } => {
                if let Some(node) = self.nodes.get_mut(*id) {
                    node.transform = *transform;
                    node.size_adjust = *mode;
                    self.bump_version(*id);
                    self.refresh_subtree_bounds(*id);
                }
            }
            InverseOp::SetTransform { id, old } => {
                if let Some(node) = self.nodes.get_mut(*id) {
                    node.transform = *old;
                    self.bump_version(*id);
                    self.refresh_subtree_bounds(*id);
                }
            }
            InverseOp::SetFlags { id, old } => {
                if let Some(node) = self.nodes.get_mut(*id) {
                    node.flags = *old;
                    self.bump_version(*id);
                }
            }
            InverseOp::SetNodeContent { id, old } => {
                if let Some(node) = self.nodes.get_mut(*id) {
                    if revision >= node.revision {
                        node.revision = revision;
                        node.content.clone_from(old);
                    }
                    self.bump_version(*id);
                    self.refresh_bounds(*id);
                }
            }
            InverseOp::SetNodeTags { id, old } => {
                if let Some(node) = self.nodes.get_mut(*id) {
                    node.tags.clone_from(old);
                    self.bump_version(*id);
                }
            }
            InverseOp::SetAttribute { target, key, old } => match target {
                crate::AttributeTarget::Node(id) => {
                    if let Some(node) = self.nodes.get_mut(*id) {
                        match old {
                            Some(value) => {
                                node.attributes.insert(key.clone(), value.clone());
                            }
                            None => {
                                node.attributes.remove(key);
                            }
                        }
                        self.bump_version(*id);
                    }
                }
                crate::AttributeTarget::Edge(id) => {
                    if let Some(edge) = self.edges.get_mut(*id) {
                        match old {
                            Some(value) => {
                                edge.attributes.insert(key.clone(), value.clone());
                            }
                            None => {
                                edge.attributes.remove(key);
                            }
                        }
                    }
                }
            },
            InverseOp::SetParent {
                id,
                old_parent,
                old_position,
            } => {
                if let Some(node) = self.nodes.get(*id) {
                    let current_parent = node.parent;
                    if let Some(parent) = current_parent {
                        if let Some(node) = self.nodes.get_mut(parent) {
                            node.children.retain(|child| child != id);
                        }
                    } else {
                        self.root_ids.retain(|root| root != id);
                    }
                    match old_parent {
                        Some(parent) => {
                            if let Some(node) = self.nodes.get_mut(*parent) {
                                let index = (*old_position).min(node.children.len());
                                node.children.insert(index, *id);
                            }
                        }
                        None => {
                            let index = (*old_position).min(self.root_ids.len());
                            self.root_ids.insert(index, *id);
                        }
                    }
                    if let Some(node) = self.nodes.get_mut(*id) {
                        node.parent = *old_parent;
                        self.bump_version(*id);
                    }
                    self.refresh_subtree_bounds(*id);
                }
            }
            InverseOp::RemoveEdge(id) => {
                self.edges.remove(*id);
            }
            InverseOp::RestoreEdge { id, edge } => {
                self.edges.insert(*id, edge.clone());
            }
            InverseOp::SetComponent {
                node,
                component,
                old,
            } => {
                match old {
                    Some(values) => {
                        let _ = self.components.set(*node, *component, values.clone());
                    }
                    None => self.components.remove(*node, *component),
                }
                self.bump_version(*node);
            }
            InverseOp::SetTextBuffer { node, old } => {
                match old {
                    Some(buffer) => {
                        self.text_buffers
                            .insert(node.get().as_u128(), buffer.clone());
                    }
                    None => {
                        self.text_buffers.remove(&node.get().as_u128());
                    }
                }
                self.bump_version(*node);
            }
            InverseOp::Custom {
                target, inverse, ..
            } => {
                // Hosts that support custom operations can intercept this
                // inverse by observing the event log; no core state is changed.
                let _ = (target, inverse);
            }
        }
    }
}

impl Document {
    pub fn undo_manager(&self) -> &crate::UndoManager {
        &self.undo_manager
    }

    pub fn clear_history(&mut self) {
        self.undo_manager.clear();
    }

    pub fn trim_history(&mut self, limit: usize) {
        self.undo_manager.trim(limit);
    }

    /// Compatibility entry point. Only the current local history tip can move.
    pub fn undo(&mut self, id: TransactionId) -> Result<(), Conflict> {
        if self
            .undo_manager
            .undo_entry()
            .map(|entry| entry.transaction)
            != Some(id)
        {
            return Err(Conflict::MissingDependency { transaction: id });
        }
        self.undo_via_manager().map(|_| ())
    }

    pub fn undo_last(&mut self) -> Result<TransactionId, Conflict> {
        let id = self
            .undo_manager
            .undo_entry()
            .ok_or_else(|| Conflict::Invalid {
                reason: "nothing to undo".into(),
            })?
            .transaction;
        self.undo_via_manager()?;
        Ok(id)
    }

    /// Replay the recorded commands, never a caller-provided replacement.
    pub fn redo_transaction(&mut self, transaction: &Transaction) -> Result<(), Conflict> {
        let matches = self.undo_manager.redo_entry().is_some_and(|entry| {
            entry.transaction == transaction.id
                && entry.op_ids.iter().all(|op| op.actor == transaction.actor)
                && transaction
                    .commands
                    .iter()
                    .map(|cmd| OpId::from_revision(cmd.revision))
                    .eq(entry.op_ids.iter().copied())
        });
        if !matches {
            return Err(Conflict::MissingDependency {
                transaction: transaction.id,
            });
        }
        self.redo_via_manager().map(|_| ())
    }

    pub fn undo_via_manager(&mut self) -> Result<Option<serde_json::Value>, Conflict> {
        self.undo_manager.check_canvas_only(false)?;
        let Some(entry) = self.undo_manager.undo_entry() else {
            return Ok(None);
        };
        let transaction = entry.transaction;
        if entry
            .inverses
            .iter()
            .any(|op| matches!(op, InverseOp::SetNodeContent { .. }))
        {
            self.check_content_history(entry, &self.recorded_payloads(entry)?, false)?;
        }
        let payload = ResolvedCommand::UndoTransaction {
            transaction,
            inverse_ops: entry.inverses.clone(),
        };
        let revision = self.next_history_revision();
        self.apply(&payload, revision)?;
        self.append_history_marker(transaction, payload, revision);
        Ok(self.undo_manager.finish_undo())
    }

    pub fn redo_via_manager(&mut self) -> Result<Option<serde_json::Value>, Conflict> {
        self.undo_manager.check_canvas_only(true)?;
        let Some(entry) = self.undo_manager.redo_entry() else {
            return Ok(None);
        };
        let transaction = entry.transaction;
        let payloads = self.recorded_payloads(entry)?;
        self.check_content_history(entry, &payloads, true)?;
        let revision = self.next_history_revision();
        let inverses = self.replay_commands(&payloads, revision)?;
        self.append_history_marker(
            transaction,
            ResolvedCommand::RedoTransaction {
                transaction,
                payloads,
            },
            revision,
        );
        Ok(self.undo_manager.finish_redo(inverses))
    }

    fn check_content_history(
        &self,
        entry: &crate::UndoEntry,
        payloads: &[ResolvedCommand],
        redo: bool,
    ) -> Result<(), Conflict> {
        let mut expected = std::collections::BTreeMap::new();
        for (cmd, inverse) in payloads.iter().zip(&entry.inverses) {
            match (cmd, inverse) {
                (ResolvedCommand::AddNode { id, .. }, _) if redo => {
                    expected.insert(*id, None);
                }
                (
                    _,
                    InverseOp::RestoreNode {
                        id, descendants, ..
                    },
                ) if !redo => {
                    expected.remove(id);
                    for (child, _) in descendants {
                        expected.remove(child);
                    }
                }
                (
                    ResolvedCommand::SetNodeContent { id, content, .. },
                    InverseOp::SetNodeContent { old, .. },
                ) => {
                    if redo {
                        expected.entry(*id).or_insert(Some(old));
                    } else {
                        expected.insert(*id, Some(content));
                    }
                }
                _ => {}
            }
        }
        for (id, wanted) in expected {
            if let Some(wanted) = wanted
                && self.nodes.get(id).map(|n| &n.content) != Some(wanted)
            {
                return Err(Conflict::Invalid {
                    reason: "node content changed since history entry".into(),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn recorded_payloads(
        &self,
        entry: &crate::UndoEntry,
    ) -> Result<Vec<ResolvedCommand>, Conflict> {
        let transaction = entry.transaction;
        let missing = || Conflict::MissingDependency { transaction };
        let &(start, end) = self
            .transaction_events
            .get(&transaction.get().as_u128())
            .ok_or_else(missing)?;
        // The approving peer can differ from the author. A shared transaction
        // id alone cannot identify an operation after log merging.
        let mut events: Vec<_> = self.event_log.entries()[start..end]
            .iter()
            .filter(|e| {
                e.transaction == transaction
                    && e.actor == e.revision.peer()
                    && entry.op_ids.get(e.sequence as usize)
                        == Some(&OpId::from_revision(e.revision))
                    && !matches!(
                        e.payload,
                        ResolvedCommand::UndoTransaction { .. }
                            | ResolvedCommand::RedoTransaction { .. }
                    )
            })
            .collect();
        events.sort_by_key(|e| e.sequence);
        if events.len() != entry.op_ids.len()
            || events
                .iter()
                .enumerate()
                .any(|(i, e)| e.sequence as usize != i)
        {
            return Err(missing());
        }
        Ok(events.into_iter().map(|e| e.payload.clone()).collect())
    }

    fn next_history_revision(&self) -> Revision {
        Revision::new(self.lamport.saturating_add(1), self.local_actor())
    }

    fn append_history_marker(
        &mut self,
        transaction: TransactionId,
        payload: ResolvedCommand,
        revision: Revision,
    ) {
        let deps = self.oplog.frontiers().clone();
        self.lamport = revision.lamport();
        let op_id = OpId::from_revision(revision);
        self.oplog
            .append(OpEntry::new(op_id, deps, payload.clone()));
        self.state.bump_state_version();
        self.clock = self.clock.saturating_add(1);
        self.event_log.append(Event::new_undo_marker(
            op_id,
            transaction,
            self.clock,
            payload,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, ActorId, AttrValue, Command, Decision, EventId, KindId, NodeId, Policy, Principal,
        PrincipalKind, Revision, Transform2D,
    };

    #[test]
    fn approval_does_not_grant_the_approvers_permissions_or_change_authorship() {
        let mut doc = Document::default();
        let owner = ActorId::from_u128(1);
        let agent = ActorId::from_u128(2);
        let other = ActorId::from_u128(3);
        doc.set_local_actor(owner);
        let mut editor = Principal::new(owner, PrincipalKind::User);
        editor
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        doc.policies_mut().add(Policy {
            id: "editor-only".into(),
            effect: Decision::Allow,
            resource: Default::default(),
            actor: editor.attributes.clone(),
            actions: vec![Action::Create],
        });
        doc.register_principal(editor);
        doc.register_principal(Principal::new(agent, PrincipalKind::Agent));
        doc.register_principal(Principal::new(other, PrincipalKind::User));
        let make_tx = |actor| {
            let id = TransactionId::new();
            Transaction::new(
                id,
                actor,
                vec![Command::new(
                    EventId::new(),
                    id,
                    actor,
                    Revision::new(1, actor),
                    vec![],
                    ResolvedCommand::AddNode {
                        id: NodeId::new(),
                        kind: KindId::from_u128(1),
                        parent: None,
                        position: 0,
                        transform: Transform2D::identity(),
                    },
                )],
            )
        };
        let before = doc.clone();
        assert!(doc.check_transaction(&make_tx(owner)).is_ok());
        assert!(matches!(
            doc.commit_approved_agent_silent(owner, make_tx(agent)),
            Err(Conflict::Invalid { reason }) if reason == "permission denied"
        ));
        assert_eq!(doc, before);
        doc.policies_mut().add(Policy {
            id: "allow-create".into(),
            effect: Decision::Allow,
            resource: Default::default(),
            actor: Default::default(),
            actions: vec![Action::Create],
        });
        let before = doc.clone();
        assert!(
            doc.commit_approved_agent_silent(other, make_tx(agent))
                .is_err()
        );
        assert!(
            doc.commit_approved_agent_silent(owner, make_tx(other))
                .is_err()
        );
        let mut mismatched = make_tx(agent);
        mismatched.commands[0].revision = Revision::new(1, owner);
        assert!(doc.commit_approved_agent_silent(owner, mismatched).is_err());
        assert_eq!(doc, before);
        doc.commit_approved_agent_silent(owner, make_tx(agent))
            .unwrap();
        assert_eq!(doc.oplog().ops()[0].id.actor, agent);
        assert_eq!(doc.undo_manager().peer(), owner);
        doc.set_local_actor(other);
        assert!(doc.undo_last().is_err());
    }
}
