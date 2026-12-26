use super::{command, doc_with_editor};
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Decision, Document, DocumentId, KindId, NodeId, Policy,
    Principal, PrincipalKind, ReadSet, ResolvedCommand, Transaction, TransactionId, Transform2D,
};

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
