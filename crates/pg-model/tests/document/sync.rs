use super::{command, doc_with_editor};
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Decision, Document, DocumentId, KindId, NodeId, Policy,
    Principal, PrincipalKind, ResolvedCommand, Transaction, TransactionId, Transform2D,
};

#[test]
fn commit_populates_oplog_and_frontiers() {
    let (mut doc, actor) = doc_with_editor();
    assert!(doc.oplog().ops().is_empty());
    assert_eq!(doc.state_version(), 0);

    let node = NodeId::from_u128(77);
    let tx = TransactionId::new();
    doc.commit(Transaction::new(
        tx,
        actor,
        vec![command(
            tx,
            actor,
            1,
            vec![],
            ResolvedCommand::AddNode {
                id: node,
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
            },
        )],
    ))
    .unwrap();

    assert_eq!(doc.oplog().ops().len(), 1);
    assert_eq!(doc.version_vector().get(actor), 1);
    assert_eq!(doc.frontiers().len(), 1);
    assert_eq!(doc.state_version(), 1);
    assert!(doc.nodes().contains(node));
}

#[test]
fn version_vector_sync_converges_oplogs() {
    use pg_model::{ChangeSet, VersionVector};

    let (mut a, actor_a) = doc_with_editor();
    let mut b = Document::new(DocumentId::new());
    let actor_b = ActorId::from_u128(2);
    let mut principal = Principal::new(actor_b, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    b.register_principal(principal);
    b.policies_mut().add(Policy {
        id: "editors-write-b".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete, Action::Read],
    });
    b.set_local_actor(actor_b);

    // Both peers edit concurrently at the same lamport time.
    let tx_a = TransactionId::from_u128(300);
    a.commit(Transaction::new(
        tx_a,
        actor_a,
        vec![command(
            tx_a,
            actor_a,
            1,
            vec![],
            ResolvedCommand::AddNode {
                id: NodeId::from_u128(301),
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
            },
        )],
    ))
    .unwrap();

    let tx_b = TransactionId::from_u128(400);
    b.commit(Transaction::new(
        tx_b,
        actor_b,
        vec![command(
            tx_b,
            actor_b,
            1,
            vec![],
            ResolvedCommand::AddNode {
                id: NodeId::from_u128(401),
                kind: KindId::from_u128(1),
                parent: None,
                position: 1,
                transform: Transform2D::at(100.0, 0.0, 10.0, 10.0),
            },
        )],
    ))
    .unwrap();

    // VV-based delta must include the concurrent same-lamport event from the
    // other actor — a single cursor could drop it.
    let vv_a = VersionVector::from_pairs(a.version_vector().pairs());
    let delta_b = b.changes_since_vv(&vv_a);
    assert_eq!(delta_b.events.len(), 1);
    a.apply_changes_vv(&delta_b).unwrap();

    let vv_b = VersionVector::from_pairs(b.version_vector().pairs());
    let delta_a = a.changes_since_vv(&vv_b);
    // A now has A's op + B's op (and B's VV already has its own).
    assert_eq!(delta_a.events.len(), 1);
    b.apply_changes_vv(&delta_a).unwrap();

    assert_eq!(a.nodes().len(), 2);
    assert_eq!(b.nodes().len(), 2);
    assert_eq!(a.oplog().ops().len(), b.oplog().ops().len());
    // Graph state converges; principals/policies/id are local config, not synced.
    assert_eq!(a.nodes(), b.nodes());
    assert_eq!(a.edges(), b.edges());
    assert_eq!(a.roots(), b.roots());
    assert_eq!(a.event_log(), b.event_log());
    let _ = ChangeSet::new(actor_a, vec![]);
}

#[test]
fn shallow_snapshot_preserves_visible_state() {
    use pg_model::Frontiers;

    let (mut doc, actor) = doc_with_editor();
    for i in 1..=3u128 {
        let tx = TransactionId::from_u128(600 + i);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![command(
                tx,
                actor,
                i as u64,
                vec![],
                ResolvedCommand::AddNode {
                    id: NodeId::from_u128(700 + i),
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: (i - 1) as u8,
                    transform: Transform2D::at(i as f64 * 10.0, 0.0, 10.0, 10.0),
                },
            )],
        ))
        .unwrap();
    }

    let tip = doc.frontiers().clone();
    let shallow = doc.shallow_snapshot(&tip);
    // Visible state preserved, history truncated to the tip ops.
    assert_eq!(shallow.nodes(), doc.nodes());
    assert_eq!(shallow.roots(), doc.roots());
    assert!(shallow.oplog().shallow_since().is_some());
    assert_eq!(shallow.oplog().ops().len(), tip.len());
    let _ = Frontiers::new();

    // Round-trip through binary preserves the shallow marker.
    let bytes = shallow.to_binary().unwrap();
    let restored = Document::from_binary(&bytes).unwrap();
    assert_eq!(restored.nodes(), doc.nodes());
    assert!(restored.oplog().shallow_since().is_some());
}
