//! Global document history backed by the `undo` crate.
//!
//! `undo::Record` is a single linear stack of edits over one target. Here the
//! target is the whole `Document`, so the entire canvas shares one global
//! undo/redo history regardless of how many nodes or component kinds exist.
//!
//! Undo content stays precise: each entry carries the deterministic inverse
//! operations produced by `Document::commit_collecting`, including cascade
//! deletes and CRDT text buffers.

use pg_model::{Conflict, Document, InverseOp, Transaction};
use undo::{Edit, Record};

/// One committed transaction, already applied to the document.
struct DocumentEdit {
    transaction: Transaction,
    inverses: Vec<InverseOp>,
}

impl Edit for DocumentEdit {
    type Target = Document;
    type Output = Result<(), Conflict>;

    /// The transaction was applied by `DocumentHistory::record` before the
    /// entry entered the stack, so applying again would double the change.
    fn edit(&mut self, _document: &mut Document) -> Self::Output {
        Ok(())
    }

    fn undo(&mut self, document: &mut Document) -> Self::Output {
        for inverse in self.inverses.iter().rev() {
            document.replay_inverse(inverse);
        }
        Ok(())
    }

    fn redo(&mut self, document: &mut Document) -> Self::Output {
        for command in &self.transaction.commands {
            document.replay_forward(&command.payload)?;
        }
        Ok(())
    }
}

pub struct DocumentHistory {
    record: Record<DocumentEdit>,
}

impl Default for DocumentHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentHistory {
    pub fn new() -> Self {
        Self {
            record: Record::new(),
        }
    }

    /// Cap the number of retained transactions. `undo::Record` defaults to an
    /// unbounded stack; a canvas usually wants a bound.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            record: Record::builder().limit(limit.max(1)).build(),
        }
    }

    /// Commit a transaction and push it onto the global history as one group.
    ///
    /// If the transaction is rejected, the document and the history are both
    /// left unchanged.
    pub fn record(
        &mut self,
        document: &mut Document,
        transaction: Transaction,
    ) -> Result<(), Conflict> {
        let inverses = document.commit_collecting(transaction.clone())?;
        // `DocumentEdit::edit` is a no-op that always returns `Ok`, because the
        // transaction was already applied above.
        let _ = self.record.edit(
            document,
            DocumentEdit {
                transaction,
                inverses,
            },
        );
        Ok(())
    }

    /// Undo the latest transaction, returning whether anything was undone.
    pub fn undo(&mut self, document: &mut Document) -> bool {
        let result = self.record.undo(document);
        match &result {
            Some(Err(error)) => log::error!(target: "pg_history", "undo replay failed: {error:?}"),
            None => log::debug!(target: "pg_history", "undo: nothing to undo"),
            _ => {}
        }
        result.is_some_and(|result| result.is_ok())
    }

    /// Redo the latest undone transaction, returning whether anything was redone.
    pub fn redo(&mut self, document: &mut Document) -> bool {
        let result = self.record.redo(document);
        match &result {
            Some(Err(error)) => log::error!(target: "pg_history", "redo replay failed: {error:?}"),
            None => log::debug!(target: "pg_history", "redo: nothing to redo"),
            _ => {}
        }
        result.is_some_and(|result| result.is_ok())
    }

    pub fn can_undo(&self) -> bool {
        self.record.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.record.can_redo()
    }

    pub fn len(&self) -> usize {
        self.record.len()
    }

    pub fn is_empty(&self) -> bool {
        self.record.is_empty()
    }

    pub fn clear(&mut self) {
        self.record.clear();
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
        let mut history = DocumentHistory::new();
        let tx = TransactionId::from_u128(100);

        history
            .record(
                &mut doc,
                Transaction::new(tx, actor, vec![add_node(tx, actor, 1, 10)]),
            )
            .unwrap();
        assert_eq!(doc.nodes().len(), 1);
        assert!(history.can_undo());

        assert!(history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 0);
        assert!(history.can_redo());

        assert!(history.redo(&mut doc));
        assert_eq!(doc.nodes().len(), 1);
    }

    #[test]
    fn one_transaction_is_one_undo_group() {
        let (mut doc, actor) = setup();
        let mut history = DocumentHistory::new();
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

        assert!(history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 0);
        assert!(!history.can_undo());
    }

    #[test]
    fn rejected_transaction_does_not_touch_history() {
        let (mut doc, _actor) = setup();
        let mut history = DocumentHistory::new();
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
        assert!(!history.can_undo());
        assert_eq!(doc.nodes().len(), 0);
    }

    #[test]
    fn new_commit_clears_redo_branch() {
        let (mut doc, actor) = setup();
        let mut history = DocumentHistory::new();
        let tx1 = TransactionId::from_u128(400);
        history
            .record(
                &mut doc,
                Transaction::new(tx1, actor, vec![add_node(tx1, actor, 1, 1)]),
            )
            .unwrap();
        history.undo(&mut doc);
        assert!(history.can_redo());

        let tx2 = TransactionId::from_u128(401);
        history
            .record(
                &mut doc,
                Transaction::new(tx2, actor, vec![add_node(tx2, actor, 2, 2)]),
            )
            .unwrap();
        assert!(!history.can_redo());
    }

    #[test]
    fn limit_bounds_the_stack() {
        let (mut doc, actor) = setup();
        let mut history = DocumentHistory::with_limit(2);
        for index in 0..4u128 {
            let tx = TransactionId::from_u128(500 + index);
            history
                .record(
                    &mut doc,
                    Transaction::new(tx, actor, vec![add_node(tx, actor, 1, index + 1)]),
                )
                .unwrap();
        }
        assert_eq!(history.len(), 2);
        assert!(history.undo(&mut doc));
        assert!(history.undo(&mut doc));
        assert!(!history.undo(&mut doc));
        assert_eq!(doc.nodes().len(), 2);
    }
}
