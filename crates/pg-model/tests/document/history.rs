use super::{command, doc_with_editor};
use pg_model::{EdgeId, KindId, NodeId, ResolvedCommand, Transaction, TransactionId, Transform2D};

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
