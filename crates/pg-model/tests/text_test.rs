use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, Decision, Document, DocumentId, EventId,
    KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Revision, TextBuffer,
    TextOp, Transaction, TransactionId, Transform2D,
};

fn command(
    tx: TransactionId,
    actor: ActorId,
    seq: u64,
    _reads: Vec<pg_model::ReadSet>,
    payload: ResolvedCommand,
) -> Command {
    Command::new(
        EventId::new(),
        tx,
        actor,
        Revision::new(seq, actor),
        vec![],
        payload,
    )
}

fn peer(actor: ActorId, id: u128) -> (Document, NodeId) {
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
        actions: vec![Action::Create, Action::Write],
    });
    doc.set_local_actor(actor);
    let node = NodeId::from_u128(40);
    let tx = TransactionId::from_u128(800);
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
    (doc, node)
}

#[test]
fn edit_text_commits_and_undo_restores_previous_buffer() {
    let actor = ActorId::from_u128(1);
    let (mut doc, node) = peer(actor, 900);

    let base = TextBuffer::new().insert_ops("hello", None, Revision::new(2, actor));
    let tx = TransactionId::from_u128(801);
    doc.commit(Transaction::new(
        tx,
        actor,
        vec![command(
            tx,
            actor,
            2,
            vec![],
            ResolvedCommand::EditText { node, ops: base },
        )],
    ))
    .unwrap();
    assert_eq!(doc.text_of(node), "hello");

    doc.undo(tx).unwrap();
    assert_eq!(doc.text_of(node), "");
    assert!(doc.text_buffer(node).is_none());
}

#[test]
fn text_buffer_survives_snapshot_round_trip() {
    let actor = ActorId::from_u128(1);
    let (mut doc, node) = peer(actor, 901);
    let ops = TextBuffer::new().insert_ops("world", None, Revision::new(2, actor));
    let tx = TransactionId::from_u128(802);
    doc.commit(Transaction::new(
        tx,
        actor,
        vec![command(
            tx,
            actor,
            2,
            vec![],
            ResolvedCommand::EditText { node, ops },
        )],
    ))
    .unwrap();

    let restored = Document::from_binary(&doc.to_binary().unwrap()).unwrap();
    assert_eq!(restored.text_of(node), "world");
}

#[test]
fn concurrent_text_edits_converge_across_peers() {
    let a = ActorId::from_u128(1);
    let b = ActorId::from_u128(2);
    let (mut left, node) = peer(a, 902);
    let (mut right, _) = peer(b, 902);

    let seed: Vec<TextOp> = TextBuffer::new().insert_ops("hi", None, Revision::new(1, a));
    for (doc, actor) in [(&mut left, a), (&mut right, a)] {
        let tx = TransactionId::from_u128(803);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![command(
                tx,
                actor,
                2,
                vec![],
                ResolvedCommand::EditText {
                    node,
                    ops: seed.clone(),
                },
            )],
        ))
        .unwrap();
    }

    let mut buffer_a = TextBuffer::new();
    buffer_a.insert_ops("hi", None, Revision::new(1, a));
    let ops_a = buffer_a.insert_ops(" A", None, Revision::new(5, a));
    let mut buffer_b = TextBuffer::new();
    buffer_b.insert_ops("hi", None, Revision::new(1, a));
    let ops_b = buffer_b.insert_ops(" B", None, Revision::new(5, b));

    let tx_a = TransactionId::from_u128(804);
    left.commit(Transaction::new(
        tx_a,
        a,
        vec![command(
            tx_a,
            a,
            3,
            vec![],
            ResolvedCommand::EditText { node, ops: ops_a },
        )],
    ))
    .unwrap();
    let tx_b = TransactionId::from_u128(805);
    right
        .commit(Transaction::new(
            tx_b,
            b,
            vec![command(
                tx_b,
                b,
                3,
                vec![],
                ResolvedCommand::EditText { node, ops: ops_b },
            )],
        ))
        .unwrap();

    let changes_a = left.changes_since(None);
    let changes_b = right.changes_since(None);
    left.apply_changes(&changes_b).unwrap();
    right.apply_changes(&changes_a).unwrap();

    assert_eq!(left.text_of(node), right.text_of(node));
    assert!(left.text_of(node).contains('A'));
    assert!(left.text_of(node).contains('B'));
}
