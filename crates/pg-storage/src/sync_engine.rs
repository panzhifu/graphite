//! Cloud sync abstraction and the engine that reconciles local documents
//! with a remote change log.

use pg_model::{ActorId, ChangeSet, Document, DocumentId, OpId, SyncCursor, VersionVector};

use crate::DocumentStore;

/// Persisted progress for one canvas. Implementations may back this with
/// SQLite or another durable metadata store.
pub trait SyncCursorStore {
    fn sync_cursor(
        &self,
        document: DocumentId,
        direction: SyncCursorDirection,
    ) -> Result<Option<SyncCursor>, String>;

    fn set_sync_cursor(
        &self,
        document: DocumentId,
        direction: SyncCursorDirection,
        cursor: SyncCursor,
    ) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncCursorDirection {
    Pull,
    Push,
}

impl SyncCursorDirection {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pull => "pull",
            Self::Push => "push",
        }
    }
}

pub trait CloudStore {
    /// Changes authored by other peers since the given cursor.
    fn pull_since(&self, cursor: Option<SyncCursor>) -> Result<ChangeSet, String>;
    /// VV-based pull. Defaults to the legacy cursor path for compatibility.
    fn pull_since_vv(&self, _vv: &VersionVector) -> Result<ChangeSet, String> {
        self.pull_since(None)
    }
    /// Legacy stores expose their progress through a full cursor pull.
    fn version_vector(&self) -> Result<VersionVector, String> {
        let mut known = VersionVector::new();
        for event in self.pull_since(None)?.events {
            known.observe(event.revision);
        }
        Ok(known)
    }
    /// Upload a batch of changes authored by `origin`.
    fn push(&mut self, origin: ActorId, changes: &ChangeSet) -> Result<(), String>;
}

#[derive(Debug)]
pub struct InMemoryCloud {
    log: ChangeSet,
    known: VersionVector,
}

impl Default for InMemoryCloud {
    fn default() -> Self {
        Self {
            log: ChangeSet::new(ActorId::from_u128(0), Vec::new()),
            known: VersionVector::new(),
        }
    }
}

impl InMemoryCloud {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn event_count(&self) -> usize {
        self.log.events.len()
    }
}

impl CloudStore for InMemoryCloud {
    fn pull_since(&self, _cursor: Option<SyncCursor>) -> Result<ChangeSet, String> {
        // A single cursor can skip concurrent edits from another actor.
        Ok(self.log.clone())
    }

    fn version_vector(&self) -> Result<VersionVector, String> {
        Ok(self.known.clone())
    }

    fn pull_since_vv(&self, vv: &VersionVector) -> Result<ChangeSet, String> {
        let mut delta = ChangeSet::new(self.log.origin, Vec::new());
        for event in &self.log.events {
            if vv.contains(event.revision) {
                continue;
            }
            delta.events.push(event.clone());
            let id = OpId::from_revision(event.revision);
            if let Some(deps) = self.log.deps.get(&id) {
                delta.deps.insert(id, deps.clone());
            }
        }
        Ok(delta)
    }

    fn push(&mut self, _origin: ActorId, changes: &ChangeSet) -> Result<(), String> {
        for event in &changes.events {
            self.known.observe(event.revision);
        }
        self.log.merge(changes.clone());
        Ok(())
    }
}

/// Coordinates a local document, its on-disk snapshot and a remote log.
pub struct SyncEngine<'a> {
    store: &'a mut dyn DocumentStore,
    cursors: Option<&'a dyn SyncCursorStore>,
}

impl<'a> SyncEngine<'a> {
    pub fn new(store: &'a mut dyn DocumentStore) -> Self {
        Self {
            store,
            cursors: None,
        }
    }

    pub fn with_cursor_store(
        store: &'a mut dyn DocumentStore,
        cursors: &'a dyn SyncCursorStore,
    ) -> Self {
        Self {
            store,
            cursors: Some(cursors),
        }
    }

    fn cursor(
        &self,
        document: &Document,
        direction: SyncCursorDirection,
        fallback: Option<SyncCursor>,
    ) -> Result<Option<SyncCursor>, String> {
        let Some(cursors) = self.cursors else {
            return Ok(fallback);
        };
        let persisted = cursors.sync_cursor(document.id, direction)?;
        Ok(match (persisted, fallback) {
            (Some(persisted), Some(fallback)) => Some(persisted.max(fallback)),
            (Some(cursor), None) | (None, Some(cursor)) => Some(cursor),
            (None, None) => None,
        })
    }

    fn save_cursor(
        &self,
        document: &Document,
        direction: SyncCursorDirection,
        cursor: SyncCursor,
    ) -> Result<(), String> {
        if let Some(cursors) = self.cursors {
            cursors.set_sync_cursor(document.id, direction, cursor)?;
        }
        Ok(())
    }

    /// Version-vector based sync: computes the delta per actor instead of
    /// relying on a single total-order cursor heuristic.
    pub fn synchronize_vv(
        &mut self,
        document: &mut Document,
        cloud: &mut dyn CloudStore,
    ) -> Result<SyncReport, String> {
        let local_changes = document.changes_since_vv(&cloud.version_vector()?);
        if !local_changes.is_empty() {
            cloud.push(document.local_actor(), &local_changes)?;
        }
        let remote = cloud.pull_since_vv(document.version_vector())?;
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
        let stored_pull = self.cursor(
            document,
            SyncCursorDirection::Pull,
            document.remote_cursor(),
        )?;
        let local_cursor = document.remote_cursor();
        let local_changes = document.changes_since(local_actor_cursor(document, local_cursor));
        if !local_changes.is_empty() {
            cloud.push(document.local_actor(), &local_changes)?;
        }
        let pushed_cursor = local_changes
            .events
            .iter()
            .map(|event| SyncCursor::new(event.revision))
            .max()
            .or(local_cursor);
        if let Some(cursor) = pushed_cursor {
            self.save_cursor(document, SyncCursorDirection::Push, cursor)?;
        }

        let remote = cloud.pull_since(stored_pull)?;
        let applied = if remote.is_empty() {
            0
        } else {
            document.apply_changes(&remote)?
        };
        self.store.save(document)?;
        if let Some(cursor) = document.remote_cursor() {
            self.save_cursor(document, SyncCursorDirection::Pull, cursor)?;
        }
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
        Action, AttrValue, Attributes, Command, Decision, Event, EventId, KindId, NodeId, Policy,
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

    #[derive(Default)]
    struct CursorMemory {
        pull: std::cell::Cell<Option<SyncCursor>>,
        push: std::cell::Cell<Option<SyncCursor>>,
    }

    impl SyncCursorStore for CursorMemory {
        fn sync_cursor(
            &self,
            _document: DocumentId,
            direction: SyncCursorDirection,
        ) -> Result<Option<SyncCursor>, String> {
            Ok(match direction {
                SyncCursorDirection::Pull => self.pull.get(),
                SyncCursorDirection::Push => self.push.get(),
            })
        }

        fn set_sync_cursor(
            &self,
            _document: DocumentId,
            direction: SyncCursorDirection,
            cursor: SyncCursor,
        ) -> Result<(), String> {
            match direction {
                SyncCursorDirection::Pull => self.pull.set(Some(cursor)),
                SyncCursorDirection::Push => self.push.set(Some(cursor)),
            }
            Ok(())
        }
    }

    #[test]
    fn persisted_cursors_survive_a_new_sync_engine() {
        #[derive(Default)]
        struct CursorCloud {
            events: Vec<Event>,
            pulls: std::cell::RefCell<Vec<Option<SyncCursor>>>,
        }

        impl CloudStore for CursorCloud {
            fn pull_since(&self, cursor: Option<SyncCursor>) -> Result<ChangeSet, String> {
                self.pulls.borrow_mut().push(cursor);
                Ok(ChangeSet::new(ActorId::from_u128(0), self.events.clone()))
            }

            fn push(&mut self, _: ActorId, changes: &ChangeSet) -> Result<(), String> {
                self.events.extend_from_slice(&changes.events);
                Ok(())
            }
        }

        let root = tempfile::tempdir().unwrap();
        let mut store = crate::FileSystemStore::new(root.path());
        let cursors = CursorMemory::default();
        let mut cloud = CursorCloud::default();
        let actor = ActorId::from_u128(1);
        let mut doc = peer_document(actor, 512);
        add_node(&mut doc, actor, 1, 1);

        let report = SyncEngine::with_cursor_store(&mut store, &cursors)
            .synchronize(&mut doc, &mut cloud)
            .unwrap();
        assert_eq!(report.pushed, 1);
        assert_eq!(cursors.push.get().map(|cursor| cursor.lamport), Some(1));
        assert_eq!(cursors.pull.get().map(|cursor| cursor.lamport), Some(1));

        add_node(&mut doc, actor, 2, 2);
        SyncEngine::with_cursor_store(&mut store, &cursors)
            .synchronize(&mut doc, &mut cloud)
            .unwrap();
        assert_eq!(cursors.push.get().map(|cursor| cursor.lamport), Some(2));
        assert_eq!(cloud.pulls.borrow().len(), 2);
        let last_pull = cloud.pulls.borrow().last().copied().flatten().unwrap();
        assert_eq!(last_pull.lamport, 2);
        assert_eq!(last_pull.actor, actor);
    }

    #[test]
    fn two_peers_sync_through_cloud() {
        let root = tempfile::tempdir().unwrap();
        let mut store = crate::FileSystemStore::new(root.path());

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
        assert_eq!(
            doc_a.changes_since(None).deps,
            doc_b.changes_since(None).deps
        );
        assert_eq!(doc_a.nodes(), doc_b.nodes());
        assert_eq!(doc_a.event_log(), doc_b.event_log());
        assert_eq!(doc_a.version_vector(), doc_b.version_vector());
        assert_eq!(doc_a.frontiers(), doc_b.frontiers());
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

    #[test]
    fn acceptance_cloud_roundtrip_keeps_dependencies() {
        let a = ActorId::from_u128(1);
        let mut doc = peer_document(a, 507);
        add_node(&mut doc, a, 1, 1);
        add_node(&mut doc, a, 2, 2);
        let changes = doc.changes_since(None);
        let mut cloud = InMemoryCloud::new();
        cloud.push(a, &changes).unwrap();
        assert_eq!(cloud.pull_since(None).unwrap().deps, changes.deps);
    }
    #[test]
    fn acceptance_vv_first_push() {
        let root = tempfile::tempdir().unwrap();
        let mut store = crate::FileSystemStore::new(root.path());
        let mut cloud = InMemoryCloud::new();
        let a = ActorId::from_u128(1);
        let mut doc = peer_document(a, 508);
        add_node(&mut doc, a, 1, 1);
        let report = SyncEngine::new(&mut store)
            .synchronize_vv(&mut doc, &mut cloud)
            .unwrap();
        assert_eq!(report.pushed, 1);
        assert_eq!(cloud.event_count(), 1);
    }

    #[test]
    fn concurrent_vv_peers_only_exchange_missing_changes() {
        let root = tempfile::tempdir().unwrap();
        let mut store = crate::FileSystemStore::new(root.path());
        let mut engine = SyncEngine::new(&mut store);
        let mut cloud = InMemoryCloud::new();
        let a = ActorId::from_u128(1);
        let b = ActorId::from_u128(2);
        let mut left = peer_document(a, 509);
        let mut right = peer_document(b, 509);
        add_node(&mut left, a, 1, 1);
        add_node(&mut right, b, 1, 2);
        let mut expected = left.changes_since(None);
        expected.merge(right.changes_since(None));

        let mut sync = |doc: &mut Document| {
            let report = engine.synchronize_vv(doc, &mut cloud).unwrap();
            (report.pushed, report.pulled)
        };
        assert_eq!(sync(&mut left), (1, 0));
        assert_eq!(sync(&mut right), (1, 1));
        assert_eq!(sync(&mut left), (0, 1));
        assert_eq!(sync(&mut right), (0, 0));
        assert_eq!(left.changes_since(None).deps, expected.deps);
        assert_eq!(right.changes_since(None).deps, expected.deps);
        assert_eq!(left.nodes(), right.nodes());
        add_node(&mut right, b, 2, 3);
        assert_eq!(sync(&mut right), (1, 0));
        assert_eq!(sync(&mut left), (0, 1));
        assert_eq!(sync(&mut left), (0, 0));
        assert_eq!(left.event_log(), right.event_log());
        assert_eq!(left.nodes().len(), 3);
        assert_eq!(left.nodes(), right.nodes());
        assert_eq!(left.version_vector(), right.version_vector());
        assert_eq!(
            left.changes_since(None).deps,
            right.changes_since(None).deps
        );
        assert_eq!(cloud.event_count(), 3);
    }

    #[test]
    fn vv_pull_returns_only_matching_dependencies_after_duplicate_uploads() {
        let actor = ActorId::from_u128(1);
        let mut doc = peer_document(actor, 510);
        add_node(&mut doc, actor, 1, 1);
        let known = doc.version_vector().clone();
        add_node(&mut doc, actor, 2, 2);
        let all = doc.changes_since(None);
        let legacy = ChangeSet::new(actor, all.events.clone());
        let mut cloud = InMemoryCloud::new();
        for batch in [&legacy, &all, &legacy] {
            cloud.push(actor, batch).unwrap();
        }
        assert_eq!(cloud.event_count(), 2);
        let delta = cloud.pull_since_vv(&known).unwrap();
        let expected = doc.changes_since_vv(&known);
        assert_eq!(delta.events, expected.events);
        assert_eq!(delta.deps, expected.deps);
        assert!(
            cloud
                .pull_since_vv(doc.version_vector())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn cursor_only_cloud_does_not_receive_repeated_vv_pushes() {
        #[derive(Default)]
        struct LegacyCloud {
            events: Vec<Event>,
            uploads: Vec<usize>,
        }
        impl CloudStore for LegacyCloud {
            fn pull_since(&self, cursor: Option<SyncCursor>) -> Result<ChangeSet, String> {
                assert!(cursor.is_none());
                Ok(ChangeSet::new(ActorId::from_u128(0), self.events.clone()))
            }
            fn push(&mut self, _: ActorId, changes: &ChangeSet) -> Result<(), String> {
                self.uploads.push(changes.events.len());
                self.events.extend_from_slice(&changes.events);
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let mut store = crate::FileSystemStore::new(root.path());
        let mut cloud = LegacyCloud::default();
        let actor = ActorId::from_u128(1);
        let mut doc = peer_document(actor, 511);
        for n in 1..=2 {
            add_node(&mut doc, actor, n, n.into());
            for expected in [1, 0] {
                let report = SyncEngine::new(&mut store)
                    .synchronize_vv(&mut doc, &mut cloud)
                    .unwrap();
                assert_eq!((report.pushed, report.pulled), (expected, 0));
            }
        }
        let mut other = peer_document(ActorId::from_u128(2), 511);
        let report = SyncEngine::new(&mut store)
            .synchronize_vv(&mut other, &mut cloud)
            .unwrap();
        assert_eq!((report.pushed, report.pulled), (0, 2));
        assert_eq!(cloud.uploads, [1, 1]);
        assert_eq!(other.nodes().len(), 2);
        assert_eq!(other.event_log(), doc.event_log());
        assert_eq!(other.version_vector(), doc.version_vector());
    }
}
