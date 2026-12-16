//! Cloud sync abstraction and the engine that reconciles local documents
//! with a remote change log.

use pg_model::{ActorId, ChangeSet, Document, DocumentId, Event, SyncCursor};

use crate::DocumentStore;

pub trait CloudStore {
    /// Changes authored by other peers since the given cursor.
    fn pull_since(&self, cursor: Option<SyncCursor>) -> Result<ChangeSet, String>;
    /// VV-based pull. Defaults to the legacy cursor path for compatibility.
    fn pull_since_vv(&self, _vv: &pg_model::VersionVector) -> Result<ChangeSet, String> {
        self.pull_since(None)
    }
    /// Upload a batch of changes authored by `origin`.
    fn push(&mut self, origin: ActorId, changes: &ChangeSet) -> Result<(), String>;
}

#[derive(Debug, Default)]
pub struct InMemoryCloud {
    events: Vec<Event>,
}

impl InMemoryCloud {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }
}

impl CloudStore for InMemoryCloud {
    fn pull_since(&self, _cursor: Option<SyncCursor>) -> Result<ChangeSet, String> {
        // Reference implementation: return the full log and rely on the
        // document's idempotent apply. Production clouds should honour the
        // cursor and return only events after it.
        let mut events = self.events.clone();
        events.sort_by_key(|event| SyncCursor::new(event.revision));
        Ok(ChangeSet::new(ActorId::from_u128(0), events))
    }

    fn push(&mut self, _origin: ActorId, changes: &ChangeSet) -> Result<(), String> {
        for event in &changes.events {
            if !self.events.iter().any(|existing| existing.id == event.id) {
                self.events.push(event.clone());
            }
        }
        Ok(())
    }
}

/// Coordinates a local document, its on-disk snapshot and a remote log.
pub struct SyncEngine<'a> {
    store: &'a mut dyn DocumentStore,
}

impl<'a> SyncEngine<'a> {
    pub fn new(store: &'a mut dyn DocumentStore) -> Self {
        Self { store }
    }

    /// Version-vector based sync: computes the delta per actor instead of
    /// relying on a single total-order cursor heuristic.
    pub fn synchronize_vv(
        &mut self,
        document: &mut Document,
        cloud: &mut dyn CloudStore,
    ) -> Result<SyncReport, String> {
        let vv = document.version_vector().clone();
        let local_changes = document.changes_since_vv(&vv);
        if !local_changes.is_empty() {
            cloud.push(document.local_actor(), &local_changes)?;
        }
        let remote = cloud.pull_since_vv(&vv)?;
        let applied = if remote.is_empty() {
            0
        } else {
            document.apply_changes_vv(&remote)?.applied
        };
        self.store.save(document)?;
        Ok(SyncReport {
            document: document.id,
            pushed: local_changes.events.len(),
            pulled: applied,
        })
    }

    /// Push local changes, pull remote changes, apply them and persist.
    pub fn synchronize(
        &mut self,
        document: &mut Document,
        cloud: &mut dyn CloudStore,
    ) -> Result<SyncReport, String> {
        let local_cursor = document.remote_cursor();
        let local_changes = document.changes_since(local_actor_cursor(document, local_cursor));
        if !local_changes.is_empty() {
            cloud.push(document.local_actor(), &local_changes)?;
        }

        let remote = cloud.pull_since(document.remote_cursor())?;
        let applied = if remote.is_empty() {
            0
        } else {
            document.apply_changes(&remote)?
        };
        self.store.save(document)?;
        Ok(SyncReport {
            document: document.id,
            pushed: if local_changes.is_empty() {
                0
            } else {
                local_changes.events.len()
            },
            pulled: applied,
        })
    }
}

/// Local changes are those after the last cursor *of another actor*. Using the
/// document's own maximum cursor would skip concurrent remote events at the
/// same Lamport time; filtering by actor keeps every local event eligible.
fn local_actor_cursor(document: &Document, cursor: Option<SyncCursor>) -> Option<SyncCursor> {
    match cursor {
        Some(cursor) if cursor.actor == document.local_actor() => None,
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub document: DocumentId,
    pub pushed: usize,
    pub pulled: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, AttrValue, Attributes, Command, Decision, EventId, KindId, NodeId, Policy,
        Principal, PrincipalKind, ResolvedCommand, Revision, Transaction, TransactionId,
        Transform2D,
    };

    fn peer_document(actor: ActorId, id: u128) -> Document {
        let mut doc = Document::new(DocumentId::from_u128(id));
        for member in [ActorId::from_u128(1), ActorId::from_u128(2)] {
            let mut principal = Principal::new(member, PrincipalKind::Agent);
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
            actions: vec![Action::Create],
        });
        doc.set_local_actor(actor);
        doc
    }

    fn add_node(doc: &mut Document, actor: ActorId, lamport: u64, id: u128) {
        let tx = TransactionId::from_u128(id + 100);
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
                    id: NodeId::from_u128(id),
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::identity(),
                },
            )],
        ))
        .unwrap();
    }

    #[test]
    fn two_peers_sync_through_cloud() {
        let root = std::env::temp_dir().join(format!("graphite-sync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = crate::FileSystemStore::new(&root);

        let a = ActorId::from_u128(1);
        let b = ActorId::from_u128(2);
        let mut doc_a = peer_document(a, 500);
        let mut doc_b = peer_document(b, 500);
        add_node(&mut doc_a, a, 1, 1);
        add_node(&mut doc_b, b, 1, 2);

        let mut cloud = InMemoryCloud::new();
        let report_a = SyncEngine::new(&mut store)
            .synchronize(&mut doc_a, &mut cloud)
            .unwrap();
        let report_b = SyncEngine::new(&mut store)
            .synchronize(&mut doc_b, &mut cloud)
            .unwrap();
        assert_eq!(report_a.pushed, 1);
        assert!(report_b.pushed >= 1);

        // Second round: each peer pulls the other's changes.
        SyncEngine::new(&mut store)
            .synchronize(&mut doc_a, &mut cloud)
            .unwrap();
        SyncEngine::new(&mut store)
            .synchronize(&mut doc_b, &mut cloud)
            .unwrap();

        assert_eq!(doc_a.nodes().len(), 2);
        assert_eq!(doc_b.nodes().len(), 2);
        // Converged state; per-replica OpLog deps/order may differ.
        assert_eq!(doc_a.nodes(), doc_b.nodes());
        assert_eq!(doc_a.event_log(), doc_b.event_log());
        assert_eq!(doc_a.version_vector(), doc_b.version_vector());
        assert_eq!(doc_a.frontiers(), doc_b.frontiers());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn in_memory_cloud_is_idempotent() {
        let mut cloud = InMemoryCloud::new();
        let actor = ActorId::from_u128(1);
        let mut doc = peer_document(actor, 501);
        add_node(&mut doc, actor, 1, 3);
        let changes = doc.changes_since(None);
        cloud.push(actor, &changes).unwrap();
        cloud.push(actor, &changes).unwrap();
        assert_eq!(cloud.event_count(), 1);
    }
}
