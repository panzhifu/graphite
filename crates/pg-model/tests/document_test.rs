use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, Decision, Document, DocumentId, EdgeId,
    EventId, KindId, NodeId, Policy, Principal, PrincipalKind, ReadSet, ResolvedCommand,
    Transaction, TransactionId, Transform2D,
};

fn doc_with_editor() -> (Document, ActorId) {
    let mut doc = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    doc.register_principal(principal);
    doc.policies_mut().add(Policy {
        id: "editors-write".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete, Action::Read],
    });
    (doc, actor)
}

fn command(
    tx: TransactionId,
    actor: ActorId,
    revision: u64,
    reads: Vec<ReadSet>,
    payload: ResolvedCommand,
) -> Command {
    Command::new(
        EventId::new(),
        tx,
        actor,
        pg_model::Revision::new(revision, actor),
        reads,
        payload,
    )
}

#[test]
fn commit_adds_node_and_undo_removes_it() {
    let (mut doc, actor) = doc_with_editor();
    let node = NodeId::from_u128(10);
    let tx = TransactionId::from_u128(100);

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
                transform: Transform2D::at(0.0, 0.0, 100.0, 60.0),
            },
        )],
    ))
    .unwrap();

    assert!(doc.nodes().get(node).is_some());
    assert_eq!(doc.roots().len(), 1);
    assert_eq!(doc.event_log().len(), 1);

    doc.undo(tx).unwrap();
    assert!(doc.nodes().get(node).is_none());
    assert!(doc.roots().is_empty());
    // History is append-only: the undo adds a compensating marker instead of
    // truncating the original event.
    assert_eq!(doc.event_log().len(), 2);
    assert_eq!(doc.oplog().ops().len(), 2);
}

#[test]
fn optimistic_lock_detects_stale_version() {
    let (mut doc, actor) = doc_with_editor();
    let node = NodeId::from_u128(10);

    let add_tx = TransactionId::from_u128(100);
    doc.commit(Transaction::new(
        add_tx,
        actor,
        vec![command(
            add_tx,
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

    let stale_tx = TransactionId::from_u128(101);
    let result = doc.commit(Transaction::new(
        stale_tx,
        actor,
        vec![command(
            stale_tx,
            actor,
            2,
            vec![ReadSet::Node {
                id: node,
                version: 0,
            }],
            ResolvedCommand::SetTransform {
                id: node,
                transform: Transform2D::at(5.0, 5.0, 10.0, 10.0),
            },
        )],
    ));
    assert!(matches!(
        result,
        Err(pg_model::Conflict::VersionMismatch { .. })
    ));
}

#[test]
fn permission_denied_for_unregistered_actor() {
    let (mut doc, _actor) = doc_with_editor();
    let stranger = ActorId::from_u128(999);
    let tx = TransactionId::from_u128(200);
    let result = doc.commit(Transaction::new(
        tx,
        stranger,
        vec![command(
            tx,
            stranger,
            1,
            vec![],
            ResolvedCommand::AddNode {
                id: NodeId::from_u128(20),
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
        )],
    ));
    assert!(matches!(result, Err(pg_model::Conflict::Invalid { .. })));
}

#[test]
fn cascade_delete_removes_children_and_edges() {
    let (mut doc, actor) = doc_with_editor();
    let parent = NodeId::from_u128(1);
    let child = NodeId::from_u128(2);
    let other = NodeId::from_u128(3);
    let edge = EdgeId::from_u128(4);
    let tx = TransactionId::from_u128(300);

    doc.commit(Transaction::new(
        tx,
        actor,
        vec![
            command(
                tx,
                actor,
                1,
                vec![],
                ResolvedCommand::AddNode {
                    id: parent,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::identity(),
                },
            ),
            command(
                tx,
                actor,
                2,
                vec![],
                ResolvedCommand::AddNode {
                    id: child,
                    kind: KindId::from_u128(1),
                    parent: Some(parent),
                    position: 0,
                    transform: Transform2D::identity(),
                },
            ),
            command(
                tx,
                actor,
                3,
                vec![],
                ResolvedCommand::AddNode {
                    id: other,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 1,
                    transform: Transform2D::identity(),
                },
            ),
            command(
                tx,
                actor,
                4,
                vec![],
                ResolvedCommand::AddEdge {
                    id: edge,
                    kind: KindId::from_u128(2),
                    source: child,
                    target: other,
                },
            ),
        ],
    ))
    .unwrap();

    assert_eq!(doc.query_descendants(parent), vec![child]);
    assert_eq!(doc.edges().len(), 1);

    let remove_tx = TransactionId::from_u128(301);
    doc.commit(Transaction::new(
        remove_tx,
        actor,
        vec![command(
            remove_tx,
            actor,
            5,
            vec![],
            ResolvedCommand::RemoveNode { id: parent },
        )],
    ))
    .unwrap();

    assert!(doc.nodes().get(parent).is_none());
    assert!(doc.nodes().get(child).is_none());
    assert!(doc.nodes().get(other).is_some());
    assert_eq!(doc.edges().len(), 0);
}

#[test]
fn undo_restores_transform_exactly() {
    let (mut doc, actor) = doc_with_editor();
    let node = NodeId::from_u128(10);
    let add_tx = TransactionId::from_u128(100);
    doc.commit(Transaction::new(
        add_tx,
        actor,
        vec![command(
            add_tx,
            actor,
            1,
            vec![],
            ResolvedCommand::AddNode {
                id: node,
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::at(1.0, 2.0, 10.0, 10.0),
            },
        )],
    ))
    .unwrap();

    let move_tx = TransactionId::from_u128(101);
    doc.commit(Transaction::new(
        move_tx,
        actor,
        vec![command(
            move_tx,
            actor,
            2,
            vec![],
            ResolvedCommand::SetTransform {
                id: node,
                transform: Transform2D::at(99.0, 88.0, 10.0, 10.0),
            },
        )],
    ))
    .unwrap();
    assert_eq!(
        doc.spatial().bounds_of(node).unwrap().rect.origin,
        pg_model::Point2D::from_f64(99.0, 88.0)
    );

    doc.undo(move_tx).unwrap();
    assert_eq!(
        doc.spatial().bounds_of(node).unwrap().rect.origin,
        pg_model::Point2D::from_f64(1.0, 2.0)
    );
}

#[test]
fn undo_restores_cascade_deleted_subtree_and_edges() {
    let (mut doc, actor) = doc_with_editor();
    let parent = NodeId::from_u128(1);
    let child = NodeId::from_u128(2);
    let other = NodeId::from_u128(3);
    let edge = EdgeId::from_u128(4);
    let seed = TransactionId::from_u128(300);
    doc.commit(Transaction::new(
        seed,
        actor,
        vec![
            command(
                seed,
                actor,
                1,
                vec![],
                ResolvedCommand::AddNode {
                    id: parent,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::identity(),
                },
            ),
            command(
                seed,
                actor,
                2,
                vec![],
                ResolvedCommand::AddNode {
                    id: child,
                    kind: KindId::from_u128(1),
                    parent: Some(parent),
                    position: 0,
                    transform: Transform2D::identity(),
                },
            ),
            command(
                seed,
                actor,
                3,
                vec![],
                ResolvedCommand::AddNode {
                    id: other,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 1,
                    transform: Transform2D::identity(),
                },
            ),
            command(
                seed,
                actor,
                4,
                vec![],
                ResolvedCommand::AddEdge {
                    id: edge,
                    kind: KindId::from_u128(2),
                    source: child,
                    target: other,
                },
            ),
        ],
    ))
    .unwrap();

    let remove_tx = TransactionId::from_u128(301);
    doc.commit(Transaction::new(
        remove_tx,
        actor,
        vec![command(
            remove_tx,
            actor,
            5,
            vec![],
            ResolvedCommand::RemoveNode { id: parent },
        )],
    ))
    .unwrap();
    assert!(doc.nodes().get(child).is_none());

    doc.undo(remove_tx).unwrap();
    assert!(doc.nodes().get(parent).is_some());
    assert!(doc.nodes().get(child).is_some());
    assert_eq!(doc.nodes().get(child).unwrap().parent, Some(parent));
    assert!(doc.edges().get(edge).is_some());
}

#[test]
fn attribute_permission_controls_write() {
    let mut doc = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::Agent);
    principal.attributes.insert("clearance", AttrValue::Int(1));
    doc.register_principal(principal);

    doc.policies_mut().add(Policy {
        id: "allow-normal".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write],
    });
    doc.policies_mut().add(Policy {
        id: "deny-secret".into(),
        effect: Decision::Deny,
        resource: Attributes::from_iter([(
            "sensitivity".to_string(),
            AttrValue::Str("secret".into()),
        )]),
        actor: Attributes::new(),
        actions: vec![Action::Write],
    });

    let node = NodeId::from_u128(5);
    let tx = TransactionId::from_u128(400);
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
                transform: Transform2D::identity(),
            },
        )],
    ))
    .unwrap();

    let mark_tx = TransactionId::from_u128(401);
    doc.commit(Transaction::new(
        mark_tx,
        actor,
        vec![command(
            mark_tx,
            actor,
            2,
            vec![],
            ResolvedCommand::SetAttribute {
                target: pg_model::AttributeTarget::Node(node),
                key: "sensitivity".into(),
                value: AttrValue::Str("secret".into()),
            },
        )],
    ))
    .unwrap();

    let write_tx = TransactionId::from_u128(402);
    let result = doc.commit(Transaction::new(
        write_tx,
        actor,
        vec![command(
            write_tx,
            actor,
            3,
            vec![],
            ResolvedCommand::SetTransform {
                id: node,
                transform: Transform2D::at(9.0, 9.0, 10.0, 10.0),
            },
        )],
    ));
    assert!(matches!(result, Err(pg_model::Conflict::Invalid { .. })));
}

#[test]
fn redo_transaction_restores_node_and_event_log() {
    let (mut doc, actor) = doc_with_editor();
    let node = NodeId::from_u128(20);
    let tx = TransactionId::from_u128(500);
    let transaction = Transaction::new(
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
                transform: Transform2D::identity(),
            },
        )],
    );

    doc.commit_silent(transaction.clone()).unwrap();
    assert_eq!(doc.event_log().len(), 1);

    doc.undo(tx).unwrap();
    assert!(doc.nodes().get(node).is_none());
    assert_eq!(doc.event_log().len(), 2); // original + compensating undo marker
    assert!(doc.undo(tx).is_err());

    doc.redo_transaction(&transaction).unwrap();
    assert!(doc.nodes().get(node).is_some());
    assert_eq!(doc.event_log().len(), 3); // + redo commit
    assert!(doc.undo(tx).is_ok());
}

#[test]
fn node_operation_commands_round_trip() {
    use pg_model::{AttrValue, NodeFlags};

    let (mut doc, actor) = doc_with_editor();
    let node = NodeId::from_u128(77);
    let tx = TransactionId::from_u128(700);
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
                transform: Transform2D::identity(),
            },
        )],
    ))
    .unwrap();

    let rename_tx = TransactionId::from_u128(701);
    doc.commit(Transaction::new(
        rename_tx,
        actor,
        vec![command(
            rename_tx,
            actor,
            2,
            vec![],
            ResolvedCommand::RenameNode {
                id: node,
                name: "角色A".into(),
            },
        )],
    ))
    .unwrap();
    assert_eq!(
        doc.nodes().get(node).unwrap().attributes.get("name"),
        Some(&AttrValue::Str("角色A".into()))
    );

    let flag_tx = TransactionId::from_u128(702);
    doc.commit(Transaction::new(
        flag_tx,
        actor,
        vec![command(
            flag_tx,
            actor,
            3,
            vec![],
            ResolvedCommand::SetNodeFlags {
                id: node,
                flags: NodeFlags::LOCKED.bits(),
                enabled: true,
            },
        )],
    ))
    .unwrap();
    assert!(
        doc.nodes()
            .get(node)
            .unwrap()
            .flags
            .contains(NodeFlags::LOCKED)
    );

    // Undo both edits and confirm flags/name are restored.
    assert!(doc.undo(flag_tx).is_ok());
    assert!(
        !doc.nodes()
            .get(node)
            .unwrap()
            .flags
            .contains(NodeFlags::LOCKED)
    );
    assert!(doc.undo(rename_tx).is_ok());
    assert!(
        doc.nodes()
            .get(node)
            .unwrap()
            .attributes
            .get("name")
            .is_none()
    );
}

#[test]
fn colliding_neighbors_finds_overlap_and_excludes_family() {
    use pg_geometry::{Point2D, Rect, Size2D};
    let (mut doc, actor) = doc_with_editor();
    let tx = TransactionId::new();

    // Two unrelated overlapping nodes.
    let a = NodeId::from_u128(1);
    let b = NodeId::from_u128(2);
    doc.commit(Transaction::new(
        tx,
        actor,
        vec![
            command(
                tx,
                actor,
                1,
                vec![],
                ResolvedCommand::AddNode {
                    id: a,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 100.0, 100.0),
                },
            ),
            command(
                tx,
                actor,
                2,
                vec![],
                ResolvedCommand::AddNode {
                    id: b,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 1,
                    transform: Transform2D::at(90.0, 20.0, 100.0, 100.0),
                },
            ),
        ],
    ))
    .unwrap();

    let bounds = Rect::new(Point2D::from_f64(0.0, 0.0), Size2D::from_f64(100.0, 100.0));
    let collisions = doc.colliding_neighbors(a, bounds);
    assert!(
        collisions.iter().any(|(id, _)| *id == b),
        "b should collide"
    );
    let push = collisions.iter().find(|(id, _)| *id == b).unwrap().1;
    assert_eq!(push.x.to_f64(), 10.0); // pushed right by 10

    // A child of `a` must be excluded even though its bounds overlap.
    let child = NodeId::from_u128(3);
    doc.commit(Transaction::new(
        TransactionId::new(),
        actor,
        vec![command(
            TransactionId::new(),
            actor,
            3,
            vec![],
            ResolvedCommand::AddNode {
                id: child,
                kind: KindId::from_u128(1),
                parent: Some(a),
                position: 0,
                transform: Transform2D::at(10.0, 10.0, 50.0, 50.0),
            },
        )],
    ))
    .unwrap();
    let collisions = doc.colliding_neighbors(a, bounds);
    assert!(
        !collisions.iter().any(|(id, _)| *id == child),
        "child must be excluded from collisions"
    );
}

#[test]
fn collision_resolution_chains_and_excludes_family() {
    use pg_model::collision::resolve_collisions;
    use std::collections::{BTreeMap, BTreeSet};

    let (mut doc, actor) = doc_with_editor();
    // Three unrelated nodes in a row: A at 0, B at 90 (overlaps A), C at 170
    // (overlaps B). Moving A right should push B, which then pushes C.
    let a = NodeId::from_u128(1);
    let b = NodeId::from_u128(2);
    let c = NodeId::from_u128(3);
    let tx = TransactionId::new();
    doc.commit(Transaction::new(
        tx,
        actor,
        vec![
            command(
                tx,
                actor,
                1,
                vec![],
                ResolvedCommand::AddNode {
                    id: a,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 100.0, 100.0),
                },
            ),
            command(
                tx,
                actor,
                2,
                vec![],
                ResolvedCommand::AddNode {
                    id: b,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 1,
                    transform: Transform2D::at(90.0, 0.0, 100.0, 100.0),
                },
            ),
            command(
                tx,
                actor,
                3,
                vec![],
                ResolvedCommand::AddNode {
                    id: c,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 2,
                    transform: Transform2D::at(170.0, 0.0, 100.0, 100.0),
                },
            ),
        ],
    ))
    .unwrap();
    let mut positions = BTreeMap::new();
    positions.insert(a, Transform2D::at(0.0, 0.0, 100.0, 100.0));
    positions.insert(b, Transform2D::at(90.0, 0.0, 100.0, 100.0));
    positions.insert(c, Transform2D::at(170.0, 0.0, 100.0, 100.0));
    let instigators: BTreeSet<NodeId> = [a].into_iter().collect();

    let resolved = resolve_collisions(positions, doc.nodes(), &instigators, Default::default());
    // A unchanged; B pushed right to >= 100; C pushed further right (>= 200).
    assert_eq!(resolved[&a].position.x.to_f64(), 0.0);
    assert!(
        resolved[&b].position.x.to_f64() >= 100.0,
        "B pushed: {}",
        resolved[&b].position.x.to_f64()
    );
    assert!(
        resolved[&c].position.x.to_f64() >= 200.0,
        "C chained: {}",
        resolved[&c].position.x.to_f64()
    );
}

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

#[test]
fn undo_redo_via_manager_restores_state_and_custom_data() {
    let (mut doc, actor) = doc_with_editor();
    doc.set_local_actor(actor);
    let node = NodeId::from_u128(900);
    let tx = TransactionId::from_u128(901);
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
    assert!(doc.nodes().contains(node));

    let state = doc.undo_via_manager().unwrap();
    assert_eq!(state, Some(serde_json::Value::Null)); // no custom state captured by default
    assert!(!doc.nodes().contains(node));
    assert_eq!(doc.undo_via_manager().unwrap(), None); // stack empty

    let state = doc.redo_via_manager().unwrap();
    assert_eq!(state, Some(serde_json::Value::Null));
    assert!(doc.nodes().contains(node));
    // Redo marker appended to OpLog.
    assert!(
        doc.oplog()
            .ops()
            .iter()
            .any(|op| matches!(op.payload, ResolvedCommand::RedoTransaction { .. }))
    );
}
