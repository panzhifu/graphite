use graphite_company_model::{CanvasRef, DocumentPinService, MemoryCanvasResolver, PinStatus};
use graphite_notes::CompositeBlocks;
use pg_error::ErrorCode;
use pg_model::{
    Action, ActorId, AssetRef, AttrValue, Attributes, Command, Decision, Document, DocumentId,
    EventId, KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Revision,
    TextBuffer, Transaction, TransactionId, Transform2D,
};

fn doc() -> (Document, ActorId, NodeId) {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "editors-write".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete, Action::Read],
    });
    let node = NodeId::from_u128(9);
    let tx = TransactionId::from_u128(100);
    document
        .commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(1, actor),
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
    (document, actor, node)
}

fn submit(
    document: &mut Document,
    actor: ActorId,
    tx: TransactionId,
    revision: u64,
    payload: ResolvedCommand,
) {
    document
        .commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(revision, actor),
                vec![],
                payload,
            )],
        ))
        .unwrap();
}

fn make_resolver<'a>(documents: Vec<&'a Document>) -> MemoryCanvasResolver<'a> {
    let mut resolver = MemoryCanvasResolver::new();
    for document in documents {
        resolver.insert(document);
    }
    resolver
}

#[test]
fn same_node_id_in_different_canvases_stays_separate() {
    let (first, actor, node) = doc();
    let (second, _, _) = doc();
    let _ = actor;
    let resolver = make_resolver(vec![&first, &second]);
    let a = DocumentPinService::pin(
        &resolver,
        CanvasRef {
            canvas_id: first.id,
            node_id: node,
        },
    )
    .unwrap();
    let b = DocumentPinService::pin(
        &resolver,
        CanvasRef {
            canvas_id: second.id,
            node_id: node,
        },
    )
    .unwrap();
    assert_ne!(a.reference.canvas_id, b.reference.canvas_id);
    assert_ne!(a.content_hash, b.content_hash);
    assert_eq!(a.version, 1);
}

#[test]
fn missing_canvas_and_missing_node_are_explicit() {
    let (document, _, node) = doc();
    let resolver = make_resolver(vec![&document]);
    let missing_canvas = CanvasRef {
        canvas_id: DocumentId::from_u128(123),
        node_id: node,
    };
    assert_eq!(
        DocumentPinService::pin(&resolver, missing_canvas)
            .unwrap_err()
            .code,
        ErrorCode::ProjectNotFound
    );
    let missing_node = CanvasRef {
        canvas_id: document.id,
        node_id: NodeId::from_u128(999),
    };
    let error = DocumentPinService::pin(&resolver, missing_node).unwrap_err();
    assert_eq!(error.code, ErrorCode::UnknownNode);
    assert_eq!(
        error.fields.get("canvas_id").map(String::as_str),
        Some(document.id.to_string().as_str())
    );
    assert_eq!(
        error.fields.get("node_id").map(String::as_str),
        Some(NodeId::from_u128(999).to_string().as_str())
    );
}

#[test]
fn content_and_asset_changes_are_detected() {
    let (mut document, actor, node) = doc();
    let reference = CanvasRef {
        canvas_id: document.id,
        node_id: node,
    };
    let initial = {
        let resolver = make_resolver(vec![&document]);
        let pin = DocumentPinService::pin(&resolver, reference).unwrap();
        assert_eq!(
            DocumentPinService::recheck(&resolver, &pin).unwrap(),
            PinStatus::Unchanged
        );
        pin
    };
    let asset = document.assets_mut().put("image/png", b"one");
    submit(
        &mut document,
        actor,
        TransactionId::from_u128(101),
        2,
        ResolvedCommand::SetAttribute {
            target: pg_model::AttributeTarget::Node(node),
            key: "asset_hash".into(),
            value: AttrValue::Str(asset.hash.clone()),
        },
    );
    {
        let resolver = make_resolver(vec![&document]);
        assert_eq!(
            DocumentPinService::recheck(&resolver, &initial).unwrap(),
            PinStatus::Changed
        );
    }

    let text = TextBuffer::new().insert_ops("hello", None, Revision::new(3, actor));
    submit(
        &mut document,
        actor,
        TransactionId::from_u128(102),
        3,
        ResolvedCommand::EditText { node, ops: text },
    );
    {
        let resolver = make_resolver(vec![&document]);
        assert_eq!(
            DocumentPinService::recheck(&resolver, &initial).unwrap(),
            PinStatus::Changed
        );
    }
}

#[test]
fn composite_asset_changes_hash() {
    let (mut document, actor, node) = doc();
    submit(
        &mut document,
        actor,
        TransactionId::from_u128(101),
        2,
        ResolvedCommand::RenameNode {
            id: node,
            name: "composite".into(),
        },
    );
    let mut blocks = CompositeBlocks::with_defaults();
    blocks.append_image(AssetRef {
        hash: "a".into(),
        mime: "image/png".into(),
    });
    let expected_version = document.version_of(node);
    submit(
        &mut document,
        actor,
        TransactionId::from_u128(102),
        3,
        ResolvedCommand::SetNodeContent {
            id: node,
            content: blocks.content().unwrap(),
            expected_version,
        },
    );
    let first = {
        let resolver = make_resolver(vec![&document]);
        DocumentPinService::pin(
            &resolver,
            CanvasRef {
                canvas_id: document.id,
                node_id: node,
            },
        )
        .unwrap()
    };
    let mut changed = blocks;
    changed.blocks[2].asset = Some(AssetRef {
        hash: "b".into(),
        mime: "image/png".into(),
    });
    let expected_version = document.version_of(node);
    submit(
        &mut document,
        actor,
        TransactionId::from_u128(103),
        4,
        ResolvedCommand::SetNodeContent {
            id: node,
            content: changed.content().unwrap(),
            expected_version,
        },
    );
    let resolver = make_resolver(vec![&document]);
    assert_eq!(
        DocumentPinService::recheck(&resolver, &first).unwrap(),
        PinStatus::Changed
    );
}

#[test]
fn pin_serializes_cleanly() {
    let (document, _, node) = doc();
    let resolver = make_resolver(vec![&document]);
    let pin = DocumentPinService::pin(
        &resolver,
        CanvasRef {
            canvas_id: document.id,
            node_id: node,
        },
    )
    .unwrap();
    let json = serde_json::to_string(&pin).unwrap();
    let restored: graphite_company_model::PinnedDocState = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, pin);
}
