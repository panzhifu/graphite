use std::collections::{BTreeMap, BTreeSet};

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
    #[serde(default, with = "wire_deps")]
    pub deps: BTreeMap<OpId, Frontiers>,
}

// JSON object keys cannot represent OpId. Keep the native map for binary codecs.
mod wire_deps {
    use super::*;
    use serde::{Deserializer, Serializer};

    type Deps = BTreeMap<OpId, Frontiers>;

    pub fn serialize<S: Serializer>(deps: &Deps, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.collect_seq(deps)
        } else {
            deps.serialize(serializer)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Deps, D::Error> {
        if !deserializer.is_human_readable() {
            return Deps::deserialize(deserializer);
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Pairs(Vec<(OpId, Frontiers)>),
            Legacy(Deps),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Pairs(pairs) => pairs.into_iter().collect(),
            Wire::Legacy(map) => map,
        })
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
        ChangeSet::new(self.local_actor(), events).with_deps(self)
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
    pub fn apply_changes(&mut self, changes: &ChangeSet) -> Result<usize, String> {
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
                    // Add-wins: a concurrent create of the same id is already
                    // represented locally; the event is still recorded so the
                    // change is idempotent on future exchanges.
                    Err(crate::Conflict::Invalid { reason })
                        if reason == "duplicate node" || reason == "invalid edge endpoints" =>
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
                        return Err(format!(
                            "failed to apply remote event {}: {:?}",
                            event.id, error
                        ));
                    }
                };
                self.lamport_mut_assign(event.revision.lamport());
                event.inverse = inverse;
                self.oplog.append(crate::OpEntry::new(
                    OpId::from_revision(event.revision),
                    deps.unwrap_or_else(|| self.oplog.frontiers().clone()),
                    event.payload.clone(),
                ));
                self.state.bump_state_version();
                self.append_event(event);
                applied += 1;
                made_progress = true;
            }
            events = deferred;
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

    #[test]
    fn legacy_json_accepts_absent_deps_and_empty_objects() {
        let [first, second, _] = chain();
        let mut target = peer(2);
        let mut legacy = serde_json::to_value(&first).unwrap();
        legacy.as_object_mut().unwrap().remove("deps");
        let decoded: ChangeSet = serde_json::from_value(legacy).unwrap();
        assert!(decoded.deps.is_empty());
        assert_eq!(target.apply_changes(&decoded).unwrap(), 1);

        let mut legacy = serde_json::to_value(&second).unwrap();
        legacy["deps"] = serde_json::json!({});
        let decoded: ChangeSet = serde_json::from_value(legacy).unwrap();
        assert_eq!(target.apply_changes(&decoded).unwrap(), 1);
        assert_eq!(
            target.oplog().ops()[1].deps,
            *second.deps.values().next().unwrap()
        );
    }

    #[test]
    fn binary_wire_keeps_the_native_dependency_map() {
        let [_, second, _] = chain();
        let bytes = bincode::serialize(&(second.origin, &second.events, &second.deps)).unwrap();
        assert_eq!(bincode::serialize(&second).unwrap(), bytes);
        assert_eq!(bincode::deserialize::<ChangeSet>(&bytes).unwrap(), second);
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
