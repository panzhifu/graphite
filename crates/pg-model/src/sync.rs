use serde::{Deserialize, Serialize};

use crate::{ActorId, Document, Event, Revision};

/// Identifies a position in the global event stream. Lamport time breaks
/// ties by actor id so the order is total and deterministic on every peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SyncCursor {
    pub lamport: u64,
    pub actor: ActorId,
}

impl SyncCursor {
    pub fn new(revision: Revision) -> Self {
        Self {
            lamport: revision.lamport(),
            actor: revision.peer(),
        }
    }
}

/// A batch of events exchanged between peers or uploaded to the cloud.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub origin: ActorId,
    pub events: Vec<Event>,
}

impl ChangeSet {
    pub fn new(origin: ActorId, events: Vec<Event>) -> Self {
        Self { origin, events }
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn cursors(&self) -> Vec<SyncCursor> {
        let mut result: Vec<SyncCursor> = self
            .events
            .iter()
            .map(|e| SyncCursor::new(e.revision))
            .collect();
        result.sort_unstable();
        result.dedup();
        result
    }

    pub fn merge(&mut self, other: ChangeSet) {
        self.events.extend(other.events);
        self.events
            .sort_by_key(|event| SyncCursor::new(event.revision));
        self.events.dedup_by_key(|event| event.id);
    }
}

/// Result of applying a remote change set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub applied: usize,
}

impl Document {
    /// Events produced locally since the given cursor, in deterministic order.
    pub fn changes_since(&self, cursor: Option<SyncCursor>) -> ChangeSet {
        let mut events: Vec<Event> = self
            .event_log()
            .entries()
            .iter()
            .filter(|event| cursor.is_none_or(|since| SyncCursor::new(event.revision) > since))
            .cloned()
            .collect();
        events.sort_by_key(|event| SyncCursor::new(event.revision));
        ChangeSet::new(self.local_actor(), events)
    }

    /// Version-vector based delta: events not yet observed by the peer. Unlike
    /// the single-cursor version, this never drops concurrent same-lamport
    /// events from other actors.
    pub fn changes_since_vv(&self, vv: &crate::VersionVector) -> ChangeSet {
        let mut events: Vec<Event> = self
            .event_log()
            .entries()
            .iter()
            .filter(|event| !vv.contains(event.revision))
            .cloned()
            .collect();
        events.sort_by_key(|event| SyncCursor::new(event.revision));
        ChangeSet::new(self.local_actor(), events)
    }

    /// Apply events authored by a remote peer. Remote events have already been
    /// authorized at the origin, so no local ABAC or optimistic-lock check is
    /// performed here; only idempotency and deterministic ordering matter.
    pub fn apply_changes(&mut self, changes: &ChangeSet) -> Result<usize, String> {
        let mut events = changes.events.clone();
        events.sort_by_key(|event| SyncCursor::new(event.revision));
        let mut applied = 0;
        for event in events {
            if self.has_event(event.id) {
                continue;
            }
            let inverse = match self.apply_remote_payload(&event.payload) {
                Ok(inverse) => inverse,
                // Add-wins: a concurrent create of the same id is already
                // represented locally; the event is still recorded so the
                // change is idempotent on future exchanges.
                Err(crate::Conflict::Invalid { reason })
                    if reason == "duplicate node" || reason == "invalid edge endpoints" =>
                {
                    crate::InverseOp::None
                }
                Err(error) => {
                    return Err(format!(
                        "failed to apply remote event {}: {:?}",
                        event.id, error
                    ));
                }
            };
            let mut stored = event.clone();
            self.lamport_mut_assign(event.revision.lamport());
            stored.inverse = inverse;
            // Mirror into the OpLog so both replicas' histories converge.
            // deps are unknown on the wire, so record the frontier observed at
            // apply time (sufficient for VV-based sync and idempotency).
            let deps = self.oplog.frontiers().clone();
            self.oplog.append(crate::OpEntry::from_revision(
                event.revision,
                deps,
                event.payload.clone(),
            ));
            self.state.bump_state_version();
            self.append_event(stored);
            applied += 1;
        }
        if applied > 0 {
            self.sort_event_log_global();
        }
        Ok(applied)
    }

    /// VV-oriented wrapper returning a structured report. The wire format is
    /// unchanged (ChangeSet); callers use `changes_since_vv` for the delta and
    /// this method for structured application.
    pub fn apply_changes_vv(&mut self, changes: &ChangeSet) -> Result<ApplyReport, String> {
        Ok(ApplyReport {
            applied: self.apply_changes(changes)?,
        })
    }

    pub fn remote_cursor(&self) -> Option<SyncCursor> {
        self.event_log()
            .entries()
            .iter()
            .map(|event| SyncCursor::new(event.revision))
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, ActorId, AttrValue, Attributes, Command, Decision, DocumentId, EventId, KindId,
        Policy, Principal, PrincipalKind, ResolvedCommand, Revision, Transaction, TransactionId,
        Transform2D,
    };

    fn peer(id: u128) -> Document {
        let actor = ActorId::from_u128(id);
        let mut doc = Document::new(DocumentId::from_u128(100));
        for peer_id in [1u128, 2] {
            let peer_actor = ActorId::from_u128(peer_id);
            let mut principal = Principal::new(peer_actor, PrincipalKind::Agent);
            principal
                .attributes
                .insert("role", AttrValue::Str("peer".into()));
            doc.register_principal(principal);
        }
        doc.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });
        doc.set_local_actor(actor);
        doc
    }

    fn add(doc: &mut Document, actor: ActorId, lamport: u64, id: u128, x: f64) {
        let tx = TransactionId::from_u128(id + 1000);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(lamport, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: crate::NodeId::from_u128(id),
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(x, 0.0, 10.0, 10.0),
                },
            )],
        ))
        .unwrap();
    }

    #[test]
    fn two_peers_converge_after_exchanging_changes() {
        let a_id = ActorId::from_u128(1);
        let b_id = ActorId::from_u128(2);
        let mut a = peer(1);
        let mut b = peer(2);

        add(&mut a, a_id, 1, 1, 10.0);
        add(&mut b, b_id, 1, 2, 20.0);

        let a_changes = a.changes_since(None);
        let b_changes = b.changes_since(None);

        assert_eq!(a.apply_changes(&b_changes).unwrap(), 1);
        assert_eq!(b.apply_changes(&a_changes).unwrap(), 1);

        assert_eq!(a.nodes().len(), 2);
        assert_eq!(b.nodes().len(), 2);
        // Visible state, events and causal summary converge. Per-replica OpLog
        // entry order and locally-observed deps are allowed to differ.
        assert_eq!(a.nodes(), b.nodes());
        assert_eq!(a.event_log(), b.event_log());
        assert_eq!(a.version_vector(), b.version_vector());
        assert_eq!(a.frontiers(), b.frontiers());
    }

    #[test]
    fn applying_same_change_twice_is_idempotent() {
        let actor = ActorId::from_u128(1);
        let mut source = peer(1);
        add(&mut source, actor, 1, 1, 10.0);
        let changes = source.changes_since(None);

        let mut target = peer(2);
        assert_eq!(target.apply_changes(&changes).unwrap(), 1);
        assert_eq!(target.apply_changes(&changes).unwrap(), 0);
        assert_eq!(target.nodes().len(), 1);
    }

    #[test]
    fn changes_since_cursor_only_returns_new_events() {
        let actor = ActorId::from_u128(1);
        let mut source = peer(1);
        add(&mut source, actor, 1, 1, 10.0);
        let cursor = source.remote_cursor();
        add(&mut source, actor, 2, 2, 20.0);

        let changes = source.changes_since(cursor);
        assert_eq!(changes.events.len(), 1);
        assert_eq!(changes.events[0].revision.lamport(), 2);
    }
}
