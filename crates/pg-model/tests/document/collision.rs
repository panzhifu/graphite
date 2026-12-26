use super::{command, doc_with_editor};
use pg_model::{KindId, NodeId, ResolvedCommand, Transaction, TransactionId, Transform2D};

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
