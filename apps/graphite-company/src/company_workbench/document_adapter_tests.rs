use super::*;
use pg_error::ErrorCode;
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Decision, Document, DocumentId, Policy, Principal,
    PrincipalKind,
};

type Service = DocumentWorkbenchService;

fn engine(canvas: u128) -> (pg_model::CommandEngine, ActorId) {
    let mut document = Document::new(DocumentId::from_u128(canvas));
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
    (pg_model::CommandEngine::new(document), actor)
}

fn reference(canvas: u128, node: u128) -> CanvasRef {
    CanvasRef {
        canvas_id: DocumentId::from_u128(canvas),
        node_id: NodeId::from_u128(node),
    }
}

fn add_simple_note(
    engine: &mut pg_model::CommandEngine,
    actor: ActorId,
    node: NodeId,
) -> Result<(), pg_model::EngineError> {
    let transaction = TransactionId::new();
    let revision = engine.revision_for(actor);
    let initial_revision = engine.revision_for(actor);
    engine.submit(Transaction::new(
        transaction,
        actor,
        vec![
            Command::new(
                EventId::new(),
                transaction,
                actor,
                revision,
                vec![],
                ResolvedCommand::AddNode {
                    id: node,
                    kind: SIMPLE_NOTE_KIND,
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 200.0, 80.0),
                },
            ),
            Command::new(
                EventId::new(),
                transaction,
                actor,
                initial_revision,
                vec![],
                graphite_notes::initial_command(node, SIMPLE_NOTE_KIND, "").unwrap(),
            ),
        ],
    ))
}

#[test]
fn markdown_round_trip_through_engine_preserves_asset_and_title() {
    let (mut engine, actor) = engine(42);
    let reference = reference(42, 9);
    let asset = Service::store_asset(&mut engine, "image/png", b"fake-png-bytes");
    let markdown = format!(
        "# 计划\n\n正文含 [链接](https://example.com/a)。\n\n- 甲\n\n![示意图](graphite-asset:{})\n",
        asset.hash
    );
    Service::import_markdown(
        &mut engine,
        reference,
        &markdown,
        actor,
        None,
        default_document_transform(),
    )
    .unwrap();

    let node = engine.document().nodes().get(reference.node_id).unwrap();
    assert_eq!(node.kind, TEXT_CARD);
    let CompanyContent::Document(doc) = CompanyContent::read(node).unwrap() else {
        panic!()
    };
    assert_eq!(doc.title, "计划");
    assert!(node.attributes.get("note.title").is_none());
    assert!(engine.assets().contains(&asset.hash));
    let exported = Service::export_markdown(&engine, reference).unwrap();
    let reparsed = parse_markdown(&exported).unwrap();
    assert_eq!(reparsed.title(), Some("计划"));
    assert!(
        reparsed.blocks.iter().any(|block| matches!(
            block,
            graphite_company_model::MarkdownBlock::Image { asset_hash, .. } if *asset_hash == asset.hash
        )),
        "asset hash must survive the round trip: {exported}"
    );
    assert!(exported.contains("正文含 [链接](https://example.com/a)。"));
}

#[test]
fn unresolved_asset_hash_fails_without_creating_the_node() {
    let (mut engine, actor) = engine(43);
    let reference = reference(43, 9);
    let error = Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n![图](graphite-asset:deadbeef)\n",
        actor,
        None,
        default_document_transform(),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    assert!(
        engine.document().nodes().get(reference.node_id).is_none(),
        "a failed import must not leave a half-created node"
    );
}

#[test]
fn edited_pin_changes_and_unedited_pin_does_not() {
    let (mut engine, actor) = engine(44);
    let reference = reference(44, 9);
    Service::create_document_node(&mut engine, reference, actor, default_document_transform())
        .unwrap();
    let baseline = Service::pin(&engine, reference).unwrap();
    assert_eq!(
        Service::recheck(&engine, reference, &baseline).unwrap(),
        PinStatus::Unchanged
    );

    Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n第一版正文。\n",
        actor,
        Some(baseline.version),
        default_document_transform(),
    )
    .unwrap();
    assert_eq!(
        Service::recheck(&engine, reference, &baseline).unwrap(),
        PinStatus::Changed
    );

    let current = Service::pin(&engine, reference).unwrap();
    Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n第一版正文。\n",
        actor,
        None,
        default_document_transform(),
    )
    .unwrap();
    assert_eq!(
        Service::recheck(&engine, reference, &current).unwrap(),
        PinStatus::Unchanged
    );
}

#[test]
fn illegal_actor_and_stale_version_fail_without_writing() {
    let (mut engine, actor) = engine(45);
    let reference = reference(45, 9);
    Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n第一版。\n",
        actor,
        None,
        default_document_transform(),
    )
    .unwrap();
    let first_pin = Service::pin(&engine, reference).unwrap();

    // Unregistered actor: the engine rejects before any write.
    let stranger = ActorId::from_u128(999);
    let error = Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n第二版。\n",
        stranger,
        None,
        default_document_transform(),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    assert_eq!(
        Service::recheck(&engine, reference, &first_pin).unwrap(),
        PinStatus::Unchanged
    );

    // Legal edit advances the version; replaying with the stale
    // expected version must be rejected by the read-set check.
    Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n第二版。\n",
        actor,
        Some(first_pin.version),
        default_document_transform(),
    )
    .unwrap();
    let second_pin = Service::pin(&engine, reference).unwrap();
    assert_ne!(second_pin.content_hash, first_pin.content_hash);
    let error = Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n第三版。\n",
        actor,
        Some(first_pin.version),
        default_document_transform(),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::CommandRejected);
    assert_eq!(
        error.fields.get("expected_version").map(String::as_str),
        Some(first_pin.version.to_string().as_str())
    );
    assert_eq!(
        Service::recheck(&engine, reference, &second_pin).unwrap(),
        PinStatus::Unchanged,
        "a conflicted submit must not write"
    );
    assert!(
        Service::export_markdown(&engine, reference)
            .unwrap()
            .contains("第二版")
    );
}

#[test]
fn cross_canvas_same_node_id_stays_isolated() {
    let (mut first, actor) = engine(46);
    let (mut second, _) = engine(47);
    let first_ref = reference(46, 9);
    let second_ref = reference(47, 9);
    for (engine, reference, text) in [
        (&mut first, first_ref, "# 甲\n\n第一画布。\n"),
        (&mut second, second_ref, "# 乙\n\n第二画布。\n"),
    ] {
        Service::import_markdown(
            engine,
            reference,
            text,
            actor,
            None,
            default_document_transform(),
        )
        .unwrap();
    }
    let second_pin = Service::pin(&second, second_ref).unwrap();
    Service::import_markdown(
        &mut first,
        first_ref,
        "# 甲\n\n第一画布改版。\n",
        actor,
        None,
        default_document_transform(),
    )
    .unwrap();
    assert_eq!(
        Service::recheck(&second, second_ref, &second_pin).unwrap(),
        PinStatus::Unchanged
    );
    assert!(
        Service::export_markdown(&first, first_ref)
            .unwrap()
            .contains("第一画布改版")
    );
    assert!(
        Service::export_markdown(&second, second_ref)
            .unwrap()
            .contains("第二画布")
    );

    // Addressing the other canvas through the wrong engine fails.
    let error = Service::export_markdown(&first, second_ref).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

#[test]
fn plain_text_edit_and_undo_restore_the_body() {
    let (mut engine, actor) = engine(48);
    let reference = reference(48, 9);
    add_simple_note(&mut engine, actor, reference.node_id).unwrap();
    let baseline = Service::pin(&engine, reference).unwrap();

    Service::replace_plain_text(&mut engine, reference, "你好，石墨。", actor, None).unwrap();
    assert_eq!(
        graphite_notes::title(engine.nodes().get(reference.node_id).unwrap()).unwrap(),
        "你好，石墨。"
    );
    assert!(
        Service::export_markdown(&engine, reference)
            .unwrap()
            .contains("你好，石墨。")
    );

    engine.undo_last().unwrap();
    assert_eq!(
        graphite_notes::title(engine.nodes().get(reference.node_id).unwrap()).unwrap(),
        ""
    );
    assert_eq!(
        Service::recheck(&engine, reference, &baseline).unwrap(),
        PinStatus::Unchanged
    );
}

#[test]
fn task_pin_flow_detects_engine_edit_and_undo_keeps_audit_events() {
    use crate::company_workbench::ledger::{MemoryTaskRepository, TaskLedger};
    use crate::company_workbench::model::{DepartmentId, EmployeeId};
    use crate::company_workbench::task::Task;

    let (mut engine, actor) = engine(49);
    let reference = reference(49, 9);
    Service::create_document_node(&mut engine, reference, actor, default_document_transform())
        .unwrap();

    let mut ledger = TaskLedger::new(MemoryTaskRepository::new());
    let task = Task::new(
        "write the doc",
        Some(DepartmentId::new("engineering").unwrap()),
        Some(EmployeeId::new("GH-0004").unwrap()),
        vec![reference],
    )
    .unwrap();
    let id = task.id();
    ledger.create(task).unwrap();
    ledger.mark_ready(id).unwrap();
    {
        let resolver = EngineCanvasResolver::new(engine.document());
        ledger.start(id, &resolver).unwrap();
        // No edit yet: completion must be refused.
        let error = ledger.propose_completion(id, &resolver).unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleData);
    }
    let baseline = ledger.get(id).unwrap().baseline_pins()[0].clone();
    let revision_before_edit = ledger.get(id).unwrap().revision();
    let events_before_edit = ledger.get(id).unwrap().events().len();

    Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n任务正文。\n",
        actor,
        Some(baseline.version),
        default_document_transform(),
    )
    .unwrap();
    // Document edits alone never rewrite the ledger.
    assert_eq!(ledger.get(id).unwrap().revision(), revision_before_edit);
    assert_eq!(ledger.get(id).unwrap().events().len(), events_before_edit);

    {
        let resolver = EngineCanvasResolver::new(engine.document());
        ledger.propose_completion(id, &resolver).unwrap();
    }
    let awaiting = ledger.get(id).unwrap();
    assert_eq!(awaiting.diffs().len(), 1);
    assert_eq!(awaiting.diffs()[0].reference, reference);
    let events_before_undo = awaiting.events().len();
    let revision_before_undo = awaiting.revision();

    // Undo reverts the body transaction only: content returns to the
    // baseline hash while the task's audit trail stays intact.
    engine.undo_last().unwrap();
    assert_eq!(
        Service::recheck(&engine, reference, &baseline).unwrap(),
        PinStatus::Unchanged
    );
    let after_undo = ledger.get(id).unwrap();
    assert_eq!(after_undo.events().len(), events_before_undo);
    assert_eq!(after_undo.revision(), revision_before_undo);
}

#[test]
fn wrong_kind_and_missing_node_are_explicit_errors() {
    let (mut engine, actor) = engine(50);
    let reference = reference(50, 9);
    add_simple_note(&mut engine, actor, reference.node_id).unwrap();
    let error = Service::import_markdown(
        &mut engine,
        reference,
        "# 标题\n\n正文。\n",
        actor,
        None,
        default_document_transform(),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgument);

    let missing = CanvasRef {
        canvas_id: DocumentId::from_u128(50),
        node_id: NodeId::from_u128(404),
    };
    assert_eq!(
        Service::export_markdown(&engine, missing).unwrap_err().code,
        ErrorCode::UnknownNode
    );
}

#[test]
fn future_document_rejects_import_block_and_text_edits_without_losing_bytes() {
    let (mut engine, actor) = engine(51);
    let reference = reference(51, 19);
    Service::create_document_node(&mut engine, reference, actor, default_document_transform())
        .unwrap();
    let expected_version = engine.version_of(reference.node_id);
    submit(
        &mut engine,
        actor,
        vec![],
        vec![ResolvedCommand::SetNodeContent {
            id: reference.node_id,
            content: pg_model::NodeContent::new(999, vec![255, 0, 2]),
            expected_version,
        }],
    )
    .unwrap();
    let before = engine.document().to_bytes().unwrap();
    assert!(
        Service::import_markdown(
            &mut engine,
            reference,
            "# 新标题",
            actor,
            None,
            default_document_transform()
        )
        .is_err()
    );
    assert!(
        Service::apply_composite_blocks(
            &mut engine,
            reference,
            &CompositeBlocks::default(),
            actor,
            None
        )
        .is_err()
    );
    assert!(Service::replace_plain_text(&mut engine, reference, "正文", actor, None).is_err());
    assert!(Service::export_markdown(&engine, reference).is_err());
    assert_eq!(engine.document().to_bytes().unwrap(), before);
}
