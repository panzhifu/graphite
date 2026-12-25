//! Canvas history policy. The document owns the only undo/redo cursor.

use pg_model::{
    ActorId, CommandEngine, CommittedEdit, Conflict, Document, Transaction, TransactionId,
};
pub use pg_model::{
    BusinessChange, BusinessHandler, BusinessReceipt, BusinessRejection, HistoryDirection,
    HistoryError, PendingRecovery,
};

#[derive(Clone, Default)]
pub struct DocumentHistory {
    limit: Option<usize>,
}

impl DocumentHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limit(limit: usize) -> Self {
        Self {
            limit: Some(limit.max(1)),
        }
    }

    pub fn execute_business(
        &self,
        engine: &mut CommandEngine,
        actor: ActorId,
        canvas: Option<Transaction>,
        changes: Vec<BusinessChange>,
        handler: &mut dyn BusinessHandler,
    ) -> Result<TransactionId, HistoryError> {
        let id = engine.execute_business(actor, canvas, changes, handler)?;
        if let Some(limit) = self.limit {
            engine.trim_history(limit);
        }
        Ok(id)
    }

    pub fn record(
        &self,
        document: &mut Document,
        transaction: Transaction,
    ) -> Result<(), Conflict> {
        document.commit_silent(transaction)?;
        self.enforce_limit(document);
        Ok(())
    }

    /// Called only after the host approves a specific agent transaction.
    pub fn record_approved_agent(
        &self,
        document: &mut Document,
        approver: ActorId,
        transaction: Transaction,
    ) -> Result<(), Conflict> {
        document.commit_approved_agent_silent(approver, transaction)?;
        self.enforce_limit(document);
        Ok(())
    }

    /// External writers already entered history at commit time.
    pub fn record_committed(&self, document: &mut Document, _edit: CommittedEdit) {
        self.enforce_limit(document);
    }

    fn enforce_limit(&self, document: &mut Document) {
        if let Some(limit) = self.limit {
            document.trim_history(limit);
        }
    }

    pub fn undo(&self, document: &mut Document) -> bool {
        match document.undo_via_manager() {
            Ok(state) => state.is_some(),
            Err(error) => {
                log::error!(target: "pg_history", "undo replay failed: {error:?}");
                false
            }
        }
    }

    pub fn redo(&self, document: &mut Document) -> bool {
        match document.redo_via_manager() {
            Ok(state) => state.is_some(),
            Err(error) => {
                log::error!(target: "pg_history", "redo replay failed: {error:?}");
                false
            }
        }
    }

    pub fn can_undo(&self, document: &Document) -> bool {
        document.undo_manager().can_undo()
    }

    pub fn can_redo(&self, document: &Document) -> bool {
        document.undo_manager().can_redo()
    }

    pub fn len(&self, document: &Document) -> usize {
        document.undo_manager().len()
    }

    pub fn is_empty(&self, document: &Document) -> bool {
        document.undo_manager().is_empty()
    }

    pub fn clear(&self, document: &mut Document) {
        document.clear_history();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, ActorId, AttrValue, Attributes, Command, Decision, DocumentId, EventId, KindId,
        NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Revision, TransactionId,
        Transform2D,
    };

    fn setup() -> (Document, ActorId) {
        let mut doc = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        doc.register_principal(principal);
        doc.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });
        (doc, actor)
    }

    fn command(tx: TransactionId, actor: ActorId, seq: u64, payload: ResolvedCommand) -> Command {
        Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(seq, actor),
            vec![],
            payload,
        )
    }

    fn add_node(tx: TransactionId, actor: ActorId, seq: u64, id: u128) -> Command {
        command(
            tx,
            actor,
            seq,
            ResolvedCommand::AddNode {
                id: NodeId::from_u128(id),
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
        )
    }

    #[test]
    fn undo_and_redo_a_node_addition() {
        let (mut doc, actor) = setup();
        let history = DocumentHistory::new();
        let tx = TransactionId::from_u128(100);

        history
            .record(
                &mut doc,
                Transaction::new(tx, actor, vec![add_node(tx, actor, 1, 10)]),
            )
            .unwrap();
        assert_eq!(doc.nodes().len(), 1);
        assert_eq!(doc.event_log().len(), 1);
        assert!(history.can_undo(&doc));

        assert!(history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 0);
        assert_eq!(doc.event_log().len(), 2); // original + undo marker
        assert!(doc.undo(tx).is_err());
        assert!(history.can_redo(&doc));

        assert!(history.redo(&mut doc));
        assert_eq!(doc.nodes().len(), 1);
        assert_eq!(doc.event_log().len(), 3); // + redo commit
    }

    #[test]
    fn one_transaction_is_one_undo_group() {
        let (mut doc, actor) = setup();
        let history = DocumentHistory::new();
        let tx = TransactionId::from_u128(200);
        history
            .record(
                &mut doc,
                Transaction::new(
                    tx,
                    actor,
                    vec![add_node(tx, actor, 1, 1), add_node(tx, actor, 2, 2)],
                ),
            )
            .unwrap();
        assert_eq!(doc.nodes().len(), 2);
        assert_eq!(doc.event_log().len(), 2);

        assert!(history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 0);
        assert_eq!(doc.event_log().len(), 3); // 2 original commands + undo marker
        assert!(!history.can_undo(&doc));
    }

    #[test]
    fn rejected_transaction_does_not_touch_history() {
        let (mut doc, _actor) = setup();
        let history = DocumentHistory::new();
        let stranger = ActorId::from_u128(999);
        let tx = TransactionId::from_u128(300);
        assert!(
            history
                .record(
                    &mut doc,
                    Transaction::new(tx, stranger, vec![add_node(tx, stranger, 1, 1)])
                )
                .is_err()
        );
        assert!(!history.can_undo(&doc));
        assert_eq!(doc.nodes().len(), 0);
    }

    #[test]
    fn new_commit_clears_redo_branch() {
        let (mut doc, actor) = setup();
        let history = DocumentHistory::new();
        let tx1 = TransactionId::from_u128(400);
        history
            .record(
                &mut doc,
                Transaction::new(tx1, actor, vec![add_node(tx1, actor, 1, 1)]),
            )
            .unwrap();
        history.undo(&mut doc);
        assert!(history.can_redo(&doc));

        let tx2 = TransactionId::from_u128(401);
        history
            .record(
                &mut doc,
                Transaction::new(tx2, actor, vec![add_node(tx2, actor, 2, 2)]),
            )
            .unwrap();
        assert!(!history.can_redo(&doc));
    }

    #[test]
    fn limit_bounds_the_stack() {
        let (mut doc, actor) = setup();
        let history = DocumentHistory::with_limit(2);
        for index in 0..4u128 {
            let tx = TransactionId::from_u128(500 + index);
            history
                .record(
                    &mut doc,
                    Transaction::new(tx, actor, vec![add_node(tx, actor, 1, index + 1)]),
                )
                .unwrap();
        }
        assert_eq!(history.len(&doc), 2);
        assert!(history.undo(&mut doc));
        assert!(history.undo(&mut doc));
        assert!(!history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 2);
    }

    fn addition(actor: ActorId, n: u64) -> Transaction {
        let tx = TransactionId::from_u128(n.into());
        Transaction::new(tx, actor, vec![add_node(tx, actor, n, n.into())])
    }

    #[test]
    fn agent_approval_is_local_to_one_transaction_and_one_peer() {
        let (mut doc, owner) = setup();
        let agent = ActorId::from_u128(2);
        doc.set_local_actor(owner);
        doc.register_principal(Principal::new(agent, PrincipalKind::Agent));
        let history = DocumentHistory::new();
        history.record(&mut doc, addition(owner, 1)).unwrap();
        let tx = TransactionId::new();
        let approved = Transaction::new(
            tx,
            agent,
            vec![add_node(tx, agent, 2, 2), add_node(tx, agent, 3, 3)],
        );
        history
            .record_approved_agent(&mut doc, owner, approved.clone())
            .unwrap();
        assert_eq!(history.len(&doc), 2);
        assert_eq!(doc.local_actor(), owner);
        assert!(doc.drain_pending_edits().is_empty());
        for event in &doc.event_log().entries()[1..] {
            assert_eq!(event.actor, agent);
            assert_eq!(event.revision.peer(), agent);
        }
        assert!(history.undo(&mut doc));
        assert_eq!(doc.roots(), &[NodeId::from_u128(1)]);
        assert_eq!(doc.event_log().entries().last().unwrap().actor, owner);

        // Same author and transaction id, but different operations. Neither
        // an ordinary commit nor remote replay grants approval.
        let ordinary = Transaction::new(tx, agent, vec![add_node(tx, agent, 5, 5)]);
        history.record(&mut doc, ordinary.clone()).unwrap();
        assert!(doc.redo_transaction(&ordinary).is_err());
        let mut remote = Document::new(doc.id);
        remote.set_local_actor(agent);
        remote.register_principal(Principal::new(agent, PrincipalKind::Agent));
        *remote.policies_mut() = doc.policies().clone();
        remote.apply_changes(&doc.changes_since(None)).unwrap();
        assert!(!history.can_undo(&remote));
        assert!(!history.can_redo(&remote));
        remote
            .commit(Transaction::new(tx, agent, vec![add_node(tx, agent, 6, 6)]))
            .unwrap();
        doc.apply_changes(&remote.changes_since(None)).unwrap();
        assert_eq!(history.len(&doc), 1);
        doc.redo_transaction(&approved).unwrap();
        assert_eq!(doc.nodes().len(), 5);
        assert!(!history.redo(&mut doc));
        assert!(history.undo(&mut doc));
        assert_eq!(doc.roots(), remote.roots());
        assert!(history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 2);
        assert!(!history.undo(&mut doc));
        assert!(history.redo(&mut doc));
        assert!(history.redo(&mut doc));
        assert_eq!(doc.nodes().len(), 5);
        remote.apply_changes(&doc.changes_since(None)).unwrap();
        assert_eq!(doc.roots(), remote.roots());
        assert_eq!(history.len(&remote), 1);
    }

    #[test]
    fn approved_edit_replaces_redo_branch_and_respects_history_limit() {
        let (mut doc, owner) = setup();
        doc.set_local_actor(owner);
        let agent = ActorId::from_u128(2);
        doc.register_principal(Principal::new(agent, PrincipalKind::Agent));
        let history = DocumentHistory::with_limit(1);
        history.record(&mut doc, addition(owner, 1)).unwrap();
        assert!(history.undo(&mut doc));
        history
            .record_approved_agent(&mut doc, owner, addition(agent, 3))
            .unwrap();
        assert!(!history.can_redo(&doc));
        history
            .record_approved_agent(&mut doc, owner, addition(agent, 4))
            .unwrap();
        assert!(history.undo(&mut doc));
        assert!(!history.undo(&mut doc));
        assert_eq!(doc.roots(), &[NodeId::from_u128(3)]);
    }

    #[test]
    fn direct_and_host_edits_share_one_cursor_even_with_late_notifications() {
        let (mut doc, actor) = setup();
        let history = DocumentHistory::new();
        let first = addition(actor, 1);
        let second = addition(actor, 2);
        history.record(&mut doc, first.clone()).unwrap();
        doc.commit(second.clone()).unwrap();
        history.record(&mut doc, addition(actor, 3)).unwrap();
        assert!(doc.undo(first.id).is_err());
        assert!(history.undo(&mut doc));
        assert_eq!(doc.undo_last().unwrap(), second.id);
        for edit in doc.drain_pending_edits() {
            history.record_committed(&mut doc, edit);
        }
        assert_eq!(history.len(&doc), 1);
        doc.undo(first.id).unwrap();
        assert!(!history.undo(&mut doc));
        assert!(doc.redo_transaction(&second).is_err());
        doc.redo_transaction(&first).unwrap();
        assert!(history.redo(&mut doc));
        assert!(history.redo(&mut doc));
        assert!(!history.redo(&mut doc));
        assert_eq!(doc.nodes().len(), 3);
        for count in (0..3).rev() {
            assert!(history.undo(&mut doc));
            assert_eq!(doc.nodes().len(), count);
        }
        assert!(!history.undo(&mut doc));
        assert!(history.redo(&mut doc));
        doc.commit(addition(actor, 14)).unwrap();
        assert!(!history.redo(&mut doc));
        assert!(doc.redo_transaction(&second).is_err());
        history.clear(&mut doc);
        assert!(doc.undo_last().is_err());
    }

    #[test]
    fn replay_is_idempotent_and_never_moves_the_receivers_cursor() {
        let (mut a, actor) = setup();
        a.set_local_actor(actor);
        let mut b = a.clone();
        let peer = ActorId::from_u128(2);
        b.set_local_actor(peer);
        b.register_principal(Principal::new(peer, PrincipalKind::User));
        let history = DocumentHistory::new();
        history.record(&mut b, addition(peer, 10)).unwrap();
        assert!(history.undo(&mut b));
        history.record(&mut a, addition(actor, 1)).unwrap();
        history.record(&mut a, addition(actor, 2)).unwrap();
        for _ in 0..2 {
            assert!(history.undo(&mut a));
        }
        b.apply_changes(&a.changes_since(None)).unwrap();
        assert!(b.nodes().is_empty());
        assert!(!history.undo(&mut b));
        assert!(history.can_redo(&b));
        a.apply_changes(&b.changes_since(None)).unwrap();
        for _ in 0..2 {
            assert!(history.redo(&mut a));
        }
        let changes = a.changes_since_vv(b.version_vector());
        assert_eq!(b.apply_changes(&changes).unwrap(), 2);
        assert_eq!(b.apply_changes(&changes).unwrap(), 0);
        assert_eq!(a.roots(), b.roots());
        assert!(b.undo(TransactionId::from_u128(2)).is_err());
        assert!(history.redo(&mut b));
        assert_eq!(b.nodes().len(), 3);
        assert!(history.undo(&mut b));
        assert_eq!(a.roots(), b.roots());
        assert!(!history.undo(&mut b));
        a.set_local_actor(peer);
        b.set_local_actor(actor);
        assert!(!history.undo(&mut a));
        assert!(!history.redo(&mut b));
    }

    #[test]
    fn conflicting_redo_is_atomic_and_retains_the_branch() {
        let (mut doc, actor) = setup();
        doc.set_local_actor(actor);
        let tx = TransactionId::new();
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![add_node(tx, actor, 1, 1), add_node(tx, actor, 2, 2)],
        ))
        .unwrap();
        doc.undo(tx).unwrap();
        let peer = ActorId::from_u128(2);
        let mut remote = doc.clone();
        remote.set_local_actor(peer);
        remote.register_principal(Principal::new(peer, PrincipalKind::User));
        let other = TransactionId::new();
        remote
            .commit(Transaction::new(
                other,
                peer,
                vec![add_node(other, peer, 4, 2)],
            ))
            .unwrap();
        doc.apply_changes(&remote.changes_since(None)).unwrap();
        let before = doc.clone();
        assert!(doc.redo_via_manager().is_err());
        assert_eq!(doc, before);
        remote.undo(other).unwrap();
        doc.apply_changes(&remote.changes_since(None)).unwrap();
        assert!(doc.redo_via_manager().unwrap().is_some());
        assert_eq!(doc.nodes().len(), 2);
        doc.undo(tx).unwrap();
        assert!(doc.nodes().is_empty());
    }

    #[test]
    fn enclosing_transaction_identifies_the_whole_group_after_log_sort() {
        let (mut doc, actor) = setup();
        let tx = TransactionId::new();
        let commands = vec![
            add_node(TransactionId::new(), actor, 1, 1),
            add_node(TransactionId::new(), actor, 2, 2),
        ];
        doc.commit(Transaction::new(tx, actor, commands)).unwrap();
        doc.undo(tx).unwrap();
        let peer = ActorId::from_u128(2);
        let mut remote = doc.clone();
        remote.set_local_actor(peer);
        remote.register_principal(Principal::new(peer, PrincipalKind::User));
        remote.commit(addition(peer, 4)).unwrap();
        doc.apply_changes(&remote.changes_since(None)).unwrap();
        assert!(doc.redo_via_manager().unwrap().is_some());
        assert_eq!(doc.nodes().len(), 3);
        doc.undo(tx).unwrap();
        assert_eq!(doc.roots(), remote.roots());
    }

    #[test]
    fn explicitly_assigned_zero_actor_is_not_replaced_by_another_writer() {
        let (mut doc, writer) = setup();
        let local = ActorId::from_u128(0);
        doc.set_local_actor(local);
        doc.commit(addition(writer, 1)).unwrap();
        assert_eq!(doc.local_actor(), local);
        assert!(doc.undo_last().is_err());
        assert!(doc.undo(TransactionId::from_u128(1)).is_err());
        assert_eq!(doc.nodes().len(), 1);
    }

    #[test]
    fn undo_after_redo_restores_the_intervening_remote_transform() {
        let (mut doc, actor) = setup();
        doc.commit(addition(actor, 1)).unwrap();
        let id = NodeId::from_u128(1);
        let moved = |actor, seq, x| {
            let tx = TransactionId::new();
            let payload = ResolvedCommand::SetTransform {
                id,
                transform: Transform2D::at(x, 0.0, 10.0, 10.0),
            };
            Transaction::new(tx, actor, vec![command(tx, actor, seq, payload)])
        };
        doc.commit(moved(actor, 2, 12.0)).unwrap();
        let tx = doc.undo_last().unwrap();
        let peer = ActorId::from_u128(2);
        let mut remote = doc.clone();
        remote.set_local_actor(peer);
        remote.register_principal(Principal::new(peer, PrincipalKind::User));
        remote.commit(moved(peer, 4, 27.0)).unwrap();
        doc.apply_changes(&remote.changes_since(None)).unwrap();
        assert!(doc.redo_via_manager().unwrap().is_some());
        assert_eq!(
            doc.nodes().get(id).unwrap().transform,
            Transform2D::at(12.0, 0.0, 10.0, 10.0)
        );
        doc.undo(tx).unwrap();
        assert_eq!(
            doc.nodes().get(id).unwrap().transform,
            remote.nodes().get(id).unwrap().transform
        );
    }
}
