use std::collections::{BTreeMap, BTreeSet};

use pg_error::{AppError, AppResult};
use serde::{Deserialize, Serialize};

use crate::{ActorId, Document, Event, Frontiers, OpId, Revision};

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
    /// Original causal dependencies of each op, keyed by OpId. Keeps the
    /// real DAG on the wire instead of substituting local apply-time frontiers.
    #[serde(with = "wire_deps")]
    pub deps: BTreeMap<OpId, Frontiers>,
}

// JSON object keys cannot represent OpId. Keep the native map for binary codecs.
mod wire_deps {
    use super::*;
    use serde::{
        Deserializer, Serializer,
        de::{Error, MapAccess, SeqAccess, Visitor},
    };

    type Deps = BTreeMap<OpId, Frontiers>;

    pub fn serialize<S: Serializer>(deps: &Deps, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.collect_seq(deps)
        } else {
            deps.serialize(serializer)
        }
    }

    struct UniqueDeps;

    impl<'de> Visitor<'de> for UniqueDeps {
        type Value = Deps;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique operation dependency pairs")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Deps, A::Error> {
            let mut deps = Deps::new();
            while let Some((id, frontier)) = seq.next_element()? {
                if deps.insert(id, frontier).is_some() {
                    return Err(A::Error::custom("duplicate operation dependency"));
                }
            }
            Ok(deps)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Deps, A::Error> {
            let mut deps = Deps::new();
            while let Some((id, frontier)) = map.next_entry()? {
                if deps.insert(id, frontier).is_some() {
                    return Err(A::Error::custom("duplicate operation dependency"));
                }
            }
            Ok(deps)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Deps, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_seq(UniqueDeps)
        } else {
            deserializer.deserialize_map(UniqueDeps)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PendingRemote {
    event: Event,
    deps: Option<Frontiers>,
}

impl ChangeSet {
    pub fn new(origin: ActorId, events: Vec<Event>) -> Self {
        Self {
            origin,
            events,
            deps: BTreeMap::new(),
        }
    }

    /// Attach the OpLog's recorded deps for a set of events.
    pub fn with_deps(mut self, doc: &Document) -> Self {
        for event in &self.events {
            let op_id = OpId::from_revision(event.revision);
            if let Some(op) = doc.oplog().ops().iter().find(|op| op.id == op_id) {
                self.deps.insert(op_id, op.deps.clone());
            }
        }
        self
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
        for (id, deps) in other.deps {
            self.deps.entry(id).or_insert(deps);
        }
        self.events.extend(other.events);
        let mut seen = BTreeSet::new();
        self.events.retain(|event| seen.insert(event.id));
        self.events
            .sort_by_key(|event| SyncCursor::new(event.revision));
    }
}

/// Result of applying a remote change set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub applied: usize,
}

impl Document {
    /// Events after the given cursor, in deterministic order.
    pub fn events_since(&self, cursor: Option<SyncCursor>) -> Vec<Event> {
        let mut events: Vec<Event> = self
            .event_log()
            .entries()
            .iter()
            .filter(|event| cursor.is_none_or(|since| SyncCursor::new(event.revision) > since))
            .cloned()
            .collect();
        events.sort_by_key(|event| SyncCursor::new(event.revision));
        events
    }

    /// Events produced locally since the given cursor, in deterministic order.
    pub fn changes_since(&self, cursor: Option<SyncCursor>) -> ChangeSet {
        ChangeSet::new(self.local_actor(), self.events_since(cursor)).with_deps(self)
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
        ChangeSet::new(self.local_actor(), events).with_deps(self)
    }

    /// Apply events authored by a remote peer. Remote events have already been
    /// authorized at the origin, so no local ABAC or optimistic-lock check is
    /// performed here; only idempotency and deterministic ordering matter.
    pub fn apply_changes(&mut self, changes: &ChangeSet) -> AppResult<usize> {
        self.undo_manager
            .check_available()
            .map_err(AppError::from)?;
        for event in &changes.events {
            if self.has_event(event.id) {
                continue;
            }
            let pending = self
                .pending_remote
                .entry(event.id)
                .or_insert_with(|| PendingRemote {
                    event: event.clone(),
                    deps: None,
                });
            if pending.deps.is_none() {
                pending.deps = changes
                    .deps
                    .get(&OpId::from_revision(pending.event.revision))
                    .cloned();
            }
        }
        let mut events: Vec<_> = self
            .pending_remote
            .values()
            .map(|pending| (SyncCursor::new(pending.event.revision), pending.event.id))
            .collect();
        events.sort_unstable();
        let mut applied = 0;

        // Retry loop: an event whose dependencies have not arrived yet is
        // deferred and retried after later events are applied.
        let mut made_progress = true;
        while made_progress && !events.is_empty() {
            made_progress = false;
            let mut deferred = Vec::new();
            for (cursor, id) in events.drain(..) {
                if self.has_event(id) {
                    self.pending_remote.remove(&id);
                    continue;
                }
                let Some(PendingRemote { mut event, deps }) = self.pending_remote.remove(&id)
                else {
                    continue;
                };
                if deps
                    .as_ref()
                    .is_some_and(|parents| parents.iter().any(|dep| !self.oplog.contains(dep)))
                {
                    self.pending_remote
                        .insert(id, PendingRemote { event, deps });
                    deferred.push((cursor, id));
                    continue;
                }
                let inverse = match self.apply(&event.payload, event.revision) {
                    Ok(inverse) => inverse,
                    // A concurrent create can conflict with the local graph. Keep
                    // its event so the peer does not retransmit it indefinitely.
                    Err(crate::Conflict::Invalid { reason })
                        if reason == "duplicate node"
                            || reason == "invalid edge endpoints"
                            || (self.has_rules()
                                && matches!(
                                    event.payload,
                                    crate::ResolvedCommand::AddEdge { .. }
                                )) =>
                    {
                        crate::InverseOp::None
                    }
                    Err(crate::Conflict::MissingDependency { .. }) => {
                        self.pending_remote
                            .insert(id, PendingRemote { event, deps });
                        deferred.push((cursor, id));
                        continue;
                    }
                    Err(error) => {
                        if applied > 0 {
                            self.sort_event_log_global();
                        }
                        return Err(AppError::from(error)
                            .context(format!("failed to apply remote event {}", event.id)));
                    }
                };
                self.lamport_mut_assign(event.revision.lamport());
                // Concurrent content writes carry the author's pre-image. The receiver's
                // arrival order must not change the replicated event or its inverse.
                if !matches!(event.payload, crate::ResolvedCommand::SetNodeContent { .. }) {
                    event.inverse = inverse;
                }
                self.oplog.append(crate::OpEntry::new(
                    OpId::from_revision(event.revision),
                    deps.unwrap_or_else(|| self.oplog.frontiers().clone()),
                    event.payload.clone(),
                ));
                self.state.bump_state_version();
                self.append_event(event);
                self.undo_manager.external_epoch += 1;
                applied += 1;
                made_progress = true;
            }
            events = deferred;
        }
        if applied > 0 {
            self.sort_event_log_global();
            let mut oplog = self.oplog().clone();
            oplog.sort_global();
            self.set_oplog(oplog);
        }
        Ok(applied)
    }

    /// VV-oriented wrapper returning a structured report. The wire format is
    /// unchanged (ChangeSet); callers use `changes_since_vv` for the delta and
    /// this method for structured application.
    pub fn apply_changes_vv(&mut self, changes: &ChangeSet) -> AppResult<ApplyReport> {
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

    fn peer(actor_id: u128) -> Document {
        let actor = ActorId::from_u128(actor_id);
        let mut doc = Document::new(DocumentId::from_u128(100));
        for peer_id in [1u128, 2, 3] {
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
        // Local append order can differ, but each op retains its original parents.
        assert_eq!(a.changes_since(None).deps, b.changes_since(None).deps);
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

    fn add_set_parent(
        doc: &mut Document,
        actor: ActorId,
        lamport: u64,
        id: u128,
        parent: Option<u128>,
    ) {
        let tx = TransactionId::from_u128(id + 2000);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(lamport, actor),
                vec![],
                ResolvedCommand::SetParent {
                    id: crate::NodeId::from_u128(id),
                    parent: parent.map(crate::NodeId::from_u128),
                    position: 0,
                },
            )],
        ))
        .unwrap();
    }

    fn chain() -> [ChangeSet; 3] {
        let mut source = peer(1);
        let actor = source.local_actor();
        [1, 2, 3].map(|n| {
            let cursor = source.remote_cursor();
            add(&mut source, actor, n, n.into(), 10.0);
            source.changes_since(cursor)
        })
    }

    #[test]
    fn delayed_batches_replay_once_when_the_first_parent_arrives() {
        let [first, second, third] = chain();
        let mut target = peer(2);
        for batch in [&third, &second, &third, &second] {
            assert_eq!(target.apply_changes(batch).unwrap(), 0);
        }
        assert_eq!(target.pending_remote.len(), 2);
        assert!(target.changes_since(None).is_empty());
        assert_eq!(target.apply_changes_vv(&first).unwrap().applied, 3);
        assert!(target.pending_remote.is_empty());
        for batch in [&first, &second, &third] {
            assert_eq!(target.apply_changes(batch).unwrap(), 0);
        }
        assert_eq!(target.oplog().ops().len(), 3);
        assert_eq!(target.nodes().len(), 3);
    }

    fn wire(batch: &ChangeSet) -> ChangeSet {
        let bytes = serde_json::to_vec(batch).unwrap();
        let decoded = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(batch, &decoded);
        decoded
    }

    #[test]
    fn forwarded_batches_keep_original_parents_across_wire_and_merge() {
        let [first, second, third] = chain();
        let mut relay = peer(2);
        add(&mut relay, ActorId::from_u128(2), 1, 4, 40.0);
        let mut downstream = peer(3);
        downstream
            .apply_changes(&wire(&relay.changes_since(None)))
            .unwrap();
        let mut late = wire(&third);
        late.merge(wire(&second));
        late.merge(wire(&second));
        assert_eq!(late.events.len(), 2);
        assert_eq!(relay.apply_changes(&wire(&late)).unwrap(), 0);
        assert_eq!(relay.apply_changes(&wire(&first)).unwrap(), 3);
        let forwarded = wire(&relay.changes_since_vv(downstream.version_vector()));
        let expected = [first, second, third]
            .into_iter()
            .flat_map(|batch| batch.deps)
            .collect();
        assert_eq!(forwarded.deps, expected);
        assert_eq!(downstream.apply_changes(&forwarded).unwrap(), 3);
        assert_eq!(
            downstream.changes_since(None).deps,
            relay.changes_since(None).deps
        );
    }

    fn apply_batches_in_any_order(batches: &[ChangeSet], indices: &[usize]) -> Document {
        let mut target = peer(99);
        for &index in indices {
            target.apply_changes(&wire(&batches[index])).unwrap();
        }
        target
    }

    fn replay_until_stable(target: &mut Document, batches: &[ChangeSet]) {
        for _ in 0..batches.len() {
            for batch in batches {
                target.apply_changes(&wire(batch)).unwrap();
            }
        }
    }

    #[test]
    fn apply_changes_converges_under_reordering_duplicates_and_partition_replay() {
        let [first, second, third] = chain();
        let batches = [first, second, third];
        let orders: [[usize; 3]; 6] = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];

        let expected = apply_batches_in_any_order(&batches, &orders[0]);
        let expected_snapshot = expected.snapshot();
        for order in orders {
            let mut target = apply_batches_in_any_order(&batches, &order);
            replay_until_stable(&mut target, &batches);
            assert_eq!(target.snapshot(), expected_snapshot);
            assert_eq!(target.nodes(), expected.nodes());
            assert_eq!(target.event_log(), expected.event_log());
            assert_eq!(target.version_vector(), expected.version_vector());
            assert_eq!(target.frontiers(), expected.frontiers());
            assert_eq!(target.oplog().ops().len(), 3);
        }
    }

    #[test]
    fn concurrent_three_replica_merge_converges_after_exchange() {
        let a_id = ActorId::from_u128(1);
        let b_id = ActorId::from_u128(2);
        let c_id = ActorId::from_u128(3);
        let mut a = peer(1);
        let mut b = peer(2);
        let mut c = peer(3);
        add(&mut a, a_id, 1, 1, 10.0);
        add(&mut b, b_id, 1, 2, 20.0);
        add(&mut c, c_id, 1, 3, 30.0);

        let changes = [
            a.changes_since(None),
            b.changes_since(None),
            c.changes_since(None),
        ];
        a.apply_changes(&wire(&changes[1])).unwrap();
        a.apply_changes(&wire(&changes[2])).unwrap();
        b.apply_changes(&wire(&changes[2])).unwrap();
        b.apply_changes(&wire(&changes[0])).unwrap();
        c.apply_changes(&wire(&changes[0])).unwrap();
        c.apply_changes(&wire(&changes[1])).unwrap();
        replay_until_stable(&mut a, &changes);
        replay_until_stable(&mut b, &changes);
        replay_until_stable(&mut c, &changes);

        let expected_snapshot = a.snapshot();
        for replica in [&b, &c] {
            assert_eq!(replica.snapshot(), expected_snapshot);
            assert_eq!(replica.nodes(), a.nodes());
            assert_eq!(replica.event_log(), a.event_log());
            assert_eq!(replica.version_vector(), a.version_vector());
            assert_eq!(replica.frontiers(), a.frontiers());
        }
    }

    #[test]
    fn concurrent_cyclic_move_is_recorded_without_corrupting_the_tree() {
        let a_id = ActorId::from_u128(1);
        let b_id = ActorId::from_u128(2);
        let mut a = peer(1);
        let mut b = peer(2);
        add(&mut a, a_id, 1, 1, 10.0);
        add(&mut a, a_id, 2, 2, 20.0);
        let base = a.changes_since(None);
        b.apply_changes(&base).unwrap();

        add_set_parent(&mut a, a_id, 3, 1, Some(2));
        add_set_parent(&mut b, b_id, 3, 2, Some(1));

        let changes_b = b.changes_since(Some(SyncCursor::new(Revision::new(2, a_id))));
        assert_eq!(a.apply_changes(&changes_b).unwrap(), 1);
        let node_a = a.nodes().get(crate::NodeId::from_u128(1)).unwrap();
        let node_b = a.nodes().get(crate::NodeId::from_u128(2)).unwrap();
        assert_eq!(node_a.parent, Some(crate::NodeId::from_u128(2)));
        assert_ne!(node_b.parent, Some(crate::NodeId::from_u128(1)));
        assert!(
            a.oplog()
                .contains(OpId::from_revision(Revision::new(3, b_id)))
        );
        assert_eq!(a.event_log().entries().len(), 4);
    }

    #[test]
    fn strict_wire_requires_json_pairs_even_when_empty() {
        let [first, _, _] = chain();
        let mut wire = serde_json::to_value(&first).unwrap();
        assert!(wire["deps"].is_array());
        assert_eq!(
            serde_json::from_value::<ChangeSet>(wire.clone()).unwrap(),
            first
        );
        wire.as_object_mut().unwrap().remove("deps");
        assert!(serde_json::from_value::<ChangeSet>(wire.clone()).is_err());
        wire["deps"] = serde_json::json!({});
        assert!(serde_json::from_value::<ChangeSet>(wire).is_err());
        let empty = ChangeSet::new(first.origin, Vec::new());
        let value = serde_json::to_value(&empty).unwrap();
        assert_eq!(value["deps"], serde_json::json!([]));
        assert_eq!(serde_json::from_value::<ChangeSet>(value).unwrap(), empty);
    }

    #[test]
    fn strict_wire_rejects_duplicate_dependency_keys() {
        let [_, second, _] = chain();
        let pair = second.deps.first_key_value().unwrap();
        let pairs = vec![pair, pair];
        let mut wire = serde_json::to_value(&second).unwrap();
        wire["deps"] = serde_json::to_value(&pairs).unwrap();
        assert!(serde_json::from_value::<ChangeSet>(wire).is_err());
        let bytes = bincode::serialize(&(second.origin, &second.events, pairs)).unwrap();
        assert!(bincode::deserialize::<ChangeSet>(&bytes).is_err());
    }

    #[test]
    fn binary_wire_keeps_the_native_dependency_map() {
        let [_, second, _] = chain();
        let bytes = bincode::serialize(&(second.origin, &second.events, &second.deps)).unwrap();
        assert_eq!(bincode::serialize(&second).unwrap(), bytes);
        assert_eq!(bincode::deserialize::<ChangeSet>(&bytes).unwrap(), second);
    }

    #[test]
    fn events_since_filters_orders_and_keeps_undo_markers() {
        let a_id = ActorId::from_u128(1);
        let b_id = ActorId::from_u128(2);
        let mut doc = peer(1);
        add(&mut doc, a_id, 1, 1, 10.0);
        add(&mut doc, b_id, 1, 2, 20.0);
        add(&mut doc, a_id, 2, 3, 30.0);

        let cursor = SyncCursor::new(Revision::new(1, a_id));
        let events = doc.events_since(Some(cursor));
        let cursors: Vec<_> = events
            .iter()
            .map(|event| SyncCursor::new(event.revision))
            .collect();
        assert_eq!(
            cursors,
            vec![
                SyncCursor::new(Revision::new(1, b_id)),
                SyncCursor::new(Revision::new(2, a_id)),
            ]
        );

        let reverse = doc.events_since(None);
        let reverse_cursors: Vec<_> = reverse
            .iter()
            .map(|event| SyncCursor::new(event.revision))
            .collect();
        assert!(reverse_cursors.windows(2).all(|pair| pair[0] < pair[1]));

        let undo = Event::new_undo_marker(
            OpId::from_revision(Revision::new(1, b_id)),
            TransactionId::from_u128(1001),
            4,
            ResolvedCommand::SetTransform {
                id: crate::NodeId::from_u128(1),
                transform: Transform2D::at(10.0, 0.0, 10.0, 10.0),
            },
        );
        doc.append_event(undo.clone());
        doc.sort_event_log_global();
        let events = doc.events_since(Some(cursor));
        assert_eq!(events.len(), 3);
        let marker_index = events
            .iter()
            .position(|event| event.sequence == 0 && event.id == undo.id)
            .expect("undo marker must be returned");
        assert!(marker_index < events.len());
        assert_eq!(
            SyncCursor::new(events[marker_index].revision),
            SyncCursor::new(undo.revision)
        );
        assert_eq!(events.last().unwrap().revision, Revision::new(2, a_id));
        assert!(events.iter().any(|event| event.revision.peer() == b_id));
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
