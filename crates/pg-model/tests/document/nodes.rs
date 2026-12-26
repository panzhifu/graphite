use super::{command, doc_with_editor};
use pg_model::{EdgeId, KindId, NodeId, ResolvedCommand, Transaction, TransactionId, Transform2D};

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
