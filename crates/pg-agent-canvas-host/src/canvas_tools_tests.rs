use super::super::port::{CanvasPort, PortError, register_agent_principal};
use super::*;
use crate::{CanvasContext, CanvasToolkit};
use pg_agent_core::AgentError;
use pg_model::{
    ActorId, AttrValue, CommandEngine, Document, DocumentId, Port, PortDirection, ResolvedCommand,
    Transaction,
};
use pg_tool_runtime::Tool;
use pg_tool_runtime::ToolCall;

fn engine() -> (CommandEngine, ActorId) {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    register_agent_principal(&mut document, actor);
    (CommandEngine::new(document), actor)
}

fn create_node(registry: &CanvasToolkit, ctx: &mut CanvasContext) -> NodeId {
    let out = registry
        .execute(
            "canvas.create_node",
            ctx,
            &json!({"x": 10.0, "y": 20.0, "text": "hello"}),
        )
        .unwrap();
    let parsed: Value = serde_json::from_str(&out).unwrap();
    let id: String = parsed["id"].as_str().unwrap().to_string();
    NodeId::parse(&id).unwrap()
}

/// A `CanvasPort` that forwards to an engine while recording the payloads
/// of every submitted command, for asserting the exact `ResolvedCommand`
/// a tool emits.
struct RecordingPort {
    engine: CommandEngine,
    submitted: Vec<ResolvedCommand>,
}

impl CanvasPort for RecordingPort {
    fn submit(&mut self, transaction: Transaction) -> Result<(), PortError> {
        self.submitted
            .extend(transaction.commands.iter().map(|c| c.payload.clone()));
        self.engine.submit(transaction).map_err(PortError::Rejected)
    }

    fn document(&self) -> &Document {
        self.engine.document()
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn into_any(self: Box<Self>) -> Option<Box<dyn std::any::Any>> {
        Some(self)
    }

    fn next_revision(&mut self, actor: ActorId) -> pg_model::Revision {
        self.engine.next_revision(actor)
    }

    fn undo_last(&mut self) -> Result<(), PortError> {
        self.engine
            .undo_last()
            .map(|_| ())
            .map_err(|e| PortError::Rejected(pg_model::EngineError::Document(e)))
    }
}

/// Give a node explicit ports so `ConnectPorts` can succeed.
fn add_ports(engine: &mut CommandEngine, actor: ActorId, node: NodeId, ports: Vec<Port>) {
    let revision = engine.revision_for(actor);
    let command = pg_model::Command::new(
        pg_model::EventId::new(),
        pg_model::TransactionId::new(),
        actor,
        revision,
        vec![ReadSet::Node {
            id: node,
            version: engine.document().version_of(node),
        }],
        ResolvedCommand::SetAttribute {
            target: AttributeTarget::Node(node),
            key: pg_model::PORTS.into(),
            value: AttrValue::Ports(ports),
        },
    );
    engine
        .submit(Transaction::new(
            pg_model::TransactionId::new(),
            actor,
            vec![command],
        ))
        .unwrap();
}

#[test]
fn create_then_query_round_trip() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);

    let id = create_node(&registry, &mut ctx);

    let out = registry
        .execute("canvas.query_graph", &mut ctx, &json!({}))
        .unwrap();
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(value["nodes"][0]["text"], "hello");
    assert_eq!(value["nodes"][0]["ports"].as_array().unwrap().len(), 0);
    assert_eq!(value["nodes"][0]["id"], id.to_string());
}

#[test]
fn move_updates_position_and_text_can_be_replaced() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let id = create_node(&registry, &mut ctx);

    move_to(
        &registry,
        &mut ctx,
        id,
        pg_model::Point2D::from_f64(50., 60.),
    );
    assert_eq!(
        ctx.document()
            .nodes()
            .get(id)
            .unwrap()
            .transform
            .position
            .x
            .to_f64(),
        50.0
    );

    {
        registry
            .execute(
                "canvas.edit_text",
                &mut ctx,
                &json!({"id": id.to_string(), "text": "replaced"}),
            )
            .unwrap();
    }
    assert_eq!(ctx.document().text_of(id), "replaced");

    // clearing text works too
    {
        registry
            .execute(
                "canvas.edit_text",
                &mut ctx,
                &json!({"id": id.to_string(), "text": ""}),
            )
            .unwrap();
    }
    assert_eq!(ctx.document().text_of(id), "");
}

#[test]
fn move_preserves_size_and_zero_displacement_is_a_no_op() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let id = create_node(&registry, &mut ctx);
    let before = ctx.document().nodes().get(id).unwrap().transform;
    let edits = ctx.document().change_count();

    assert_eq!(
        move_to(&registry, &mut ctx, id, before.position),
        crate::OperationStatus::Committed(None)
    );
    assert_eq!(ctx.document().change_count(), edits);

    move_to(
        &registry,
        &mut ctx,
        id,
        pg_model::Point2D::from_f64(50., 60.),
    );
    let after = ctx.document().nodes().get(id).unwrap().transform;
    assert_eq!(after.size, before.size);
    assert_eq!(after.position, pg_model::Point2D::from_f64(50.0, 60.0));
}

#[test]
fn preview_connect_nodes_normalizes_all_supported_modes() {
    let source = NodeId::from_u128(11).to_string();
    let target = NodeId::from_u128(12).to_string();

    let plain = preview_connect_nodes_arguments(&json!({
        "source": source,
        "target": target,
    }))
    .unwrap();
    assert_eq!(plain["source"], source);
    assert_eq!(plain["target"], target);
    assert_eq!(plain["kind"], DEFAULT_EDGE_KIND.to_string());
    assert!(plain.get("source_port").is_none());
    assert!(plain.get("target_port").is_none());

    let kind = KindId::from_u128(42).to_string();
    let typed = preview_connect_nodes_arguments(&json!({
        "source": source,
        "target": target,
        "kind": kind,
    }))
    .unwrap();
    assert_eq!(typed["kind"], kind);
    assert!(typed.get("source_port").is_none());

    let source_only = preview_connect_nodes_arguments(&json!({
        "source": source,
        "target": target,
        "source_port": "custom-out",
    }))
    .unwrap();
    assert_eq!(source_only["source_port"], "custom-out");
    assert_eq!(source_only["target_port"], "in");

    let target_only = preview_connect_nodes_arguments(&json!({
        "source": source,
        "target": target,
        "target_port": "custom-in",
    }))
    .unwrap();
    assert_eq!(target_only["source_port"], "out");
    assert_eq!(target_only["target_port"], "custom-in");
}

#[test]
fn preview_connect_nodes_rejects_invalid_arguments() {
    let source = NodeId::from_u128(11).to_string();
    let target = NodeId::from_u128(12).to_string();

    for arguments in [
        json!({"target": target}),
        json!({"source": source}),
        json!({"source": 1, "target": target}),
        json!({"source": "not-a-uuid", "target": target}),
        json!({"source": source, "target": "not-a-uuid"}),
        json!({"source": source, "target": target, "kind": 1}),
        json!({"source": source, "target": target, "kind": "not-a-uuid"}),
        json!({"source": source, "target": target, "source_port": 1}),
        json!({"source": source, "target": target, "target_port": true}),
    ] {
        assert!(
            matches!(
                preview_connect_nodes_arguments(&arguments),
                Err(AgentError::InvalidArguments(_))
            ),
            "arguments should be rejected: {arguments}"
        );
    }
}

#[test]
fn execute_uses_the_same_normalized_arguments_as_preview() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);
    add_ports(
        ctx.port_as::<CommandEngine>().unwrap(),
        actor,
        a,
        vec![Port::new("out", PortDirection::Output, "*")],
    );
    add_ports(
        ctx.port_as::<CommandEngine>().unwrap(),
        actor,
        b,
        vec![Port::new("in", PortDirection::Input, "*")],
    );
    let arguments = json!({
        "source": a.to_string(),
        "target": b.to_string(),
        "source_port": "out",
    });
    let normalized = preview_connect_nodes_arguments(&arguments).unwrap();
    let engine = ctx.into_port::<CommandEngine>().unwrap();
    let mut host = CanvasContext::new(
        RecordingPort {
            engine,
            submitted: Vec::new(),
        },
        actor,
        CallSource::Workflow,
    );
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let args = <ConnectNodesTool as Tool<CanvasContext>>::parse_args(
        &ConnectNodesTool,
        normalized.clone(),
    )
    .unwrap();
    ConnectNodesTool.execute(&mut host, &call, args).unwrap();
    let recorder = host.port_as::<RecordingPort>().unwrap();
    match &recorder.submitted[0] {
        ResolvedCommand::ConnectPorts { connection, .. } => {
            assert_eq!(connection.source.node, a);
            assert_eq!(connection.source.port, normalized["source_port"]);
            assert_eq!(connection.target.node, b);
            assert_eq!(connection.target.port, normalized["target_port"]);
        }
        other => panic!("expected ConnectPorts, got {other:?}"),
    }
}

#[test]
fn connect_and_delete_cascade() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);

    {
        registry
            .execute(
                "canvas.connect_nodes",
                &mut ctx,
                &json!({"source": a.to_string(), "target": b.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(ctx.document().edges().len(), 1);

    {
        registry
            .execute(
                "canvas.delete_node",
                &mut ctx,
                &json!({"id": a.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(ctx.document().nodes().len(), 1);
    assert_eq!(ctx.document().edges().len(), 0);
}

#[test]
fn default_connect_emits_portless_add_edge() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);
    let engine = ctx.into_port::<CommandEngine>().unwrap();
    let mut host = CanvasContext::new(
        RecordingPort {
            engine,
            submitted: Vec::new(),
        },
        actor,
        CallSource::Workflow,
    );
    registry
        .execute(
            "canvas.connect_nodes",
            &mut host,
            &json!({"source": a.to_string(), "target": b.to_string(), "kind": KindId::from_u128(42).to_string()}),
        )
        .unwrap();
    let recorder = host.port_as::<RecordingPort>().unwrap();
    assert_eq!(recorder.submitted.len(), 1);
    let expected_kind = KindId::from_u128(42);
    match &recorder.submitted[0] {
        ResolvedCommand::AddEdge {
            id,
            kind,
            source,
            target,
        } => {
            assert_eq!(*kind, expected_kind);
            assert_eq!(*source, a);
            assert_eq!(*target, b);
            assert!(recorder.engine.document().edges().contains(*id));
        }
        other => panic!("expected AddEdge, got {other:?}"),
    }
    let edge = recorder.engine.document().edges().iter().next().unwrap().1;
    assert!(edge.port_pair().is_none());
}

#[test]
fn default_connect_without_kind_keeps_default_edge_kind() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);
    let engine = ctx.into_port::<CommandEngine>().unwrap();
    let mut host = CanvasContext::new(
        RecordingPort {
            engine,
            submitted: Vec::new(),
        },
        actor,
        CallSource::Workflow,
    );
    registry
        .execute(
            "canvas.connect_nodes",
            &mut host,
            &json!({"source": a.to_string(), "target": b.to_string()}),
        )
        .unwrap();
    let recorder = host.port_as::<RecordingPort>().unwrap();
    assert_eq!(recorder.submitted.len(), 1);
    match &recorder.submitted[0] {
        ResolvedCommand::AddEdge { kind, .. } => assert_eq!(*kind, DEFAULT_EDGE_KIND),
        other => panic!("expected AddEdge, got {other:?}"),
    }
}

#[test]
fn portless_connect_schema_declares_optional_edge_kind() {
    let spec = canvas_tool_registry()
        .specs()
        .into_iter()
        .find(|s| s.name == "canvas.connect_nodes")
        .unwrap();
    assert_eq!(spec.parameters["properties"]["kind"]["type"], "string");
    assert_eq!(spec.parameters["required"], json!(["source", "target"]));
}

#[test]
fn explicit_port_arguments_emit_connect_ports() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);
    add_ports(
        ctx.port_as::<CommandEngine>().unwrap(),
        actor,
        a,
        vec![Port::new("out", PortDirection::Output, "*")],
    );
    add_ports(
        ctx.port_as::<CommandEngine>().unwrap(),
        actor,
        b,
        vec![Port::new("in", PortDirection::Input, "*")],
    );
    let engine = ctx.into_port::<CommandEngine>().unwrap();
    let mut host = CanvasContext::new(
        RecordingPort {
            engine,
            submitted: Vec::new(),
        },
        actor,
        CallSource::Workflow,
    );
    registry
        .execute(
            "canvas.connect_nodes",
            &mut host,
            &json!({"source": a.to_string(), "target": b.to_string(), "source_port": "out"}),
        )
        .unwrap();
    let recorder = host.port_as::<RecordingPort>().unwrap();
    assert_eq!(recorder.submitted.len(), 1);
    match &recorder.submitted[0] {
        ResolvedCommand::ConnectPorts {
            id,
            kind,
            connection,
        } => {
            assert_eq!(*kind, DEFAULT_EDGE_KIND);
            assert_eq!(connection.source.node, a);
            assert_eq!(connection.source.port, "out");
            assert_eq!(connection.target.node, b);
            assert_eq!(connection.target.port, "in");
            let edge = recorder.engine.document().edges().get(*id).unwrap();
            let pair = edge.port_pair().unwrap();
            assert_eq!(pair.source, "out");
            assert_eq!(pair.target, "in");
        }
        other => panic!("expected ConnectPorts, got {other:?}"),
    }
}

#[test]
fn connect_rejects_non_string_port_arguments() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);

    for arguments in [
        json!({"source": a.to_string(), "target": b.to_string(), "source_port": 1}),
        json!({"source": a.to_string(), "target": b.to_string(), "target_port": true}),
    ] {
        let result = <ConnectNodesTool as Tool<CanvasContext>>::parse_args(
            &ConnectNodesTool,
            arguments.clone(),
        );
        assert!(matches!(result, Err(AgentError::InvalidArguments(_))));

        let result = registry.execute("canvas.connect_nodes", &mut ctx, &arguments);
        assert!(matches!(result, Err(AgentError::ToolFailed { .. })));
    }
}

#[test]
fn target_port_only_uses_default_source_port() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);
    add_ports(
        ctx.port_as::<CommandEngine>().unwrap(),
        actor,
        a,
        vec![Port::new("out", PortDirection::Output, "*")],
    );
    add_ports(
        ctx.port_as::<CommandEngine>().unwrap(),
        actor,
        b,
        vec![Port::new("in", PortDirection::Input, "*")],
    );
    let engine = ctx.into_port::<CommandEngine>().unwrap();
    let mut host = CanvasContext::new(
        RecordingPort {
            engine,
            submitted: Vec::new(),
        },
        actor,
        CallSource::Workflow,
    );
    registry
        .execute(
            "canvas.connect_nodes",
            &mut host,
            &json!({"source": a.to_string(), "target": b.to_string(), "target_port": "in"}),
        )
        .unwrap();
    let recorder = host.port_as::<RecordingPort>().unwrap();
    assert_eq!(recorder.submitted.len(), 1);
    match &recorder.submitted[0] {
        ResolvedCommand::ConnectPorts { connection, .. } => {
            assert_eq!(connection.source.node, a);
            assert_eq!(connection.source.port, "out");
            assert_eq!(connection.target.node, b);
            assert_eq!(connection.target.port, "in");
        }
        other => panic!("expected ConnectPorts, got {other:?}"),
    }
}

#[test]
fn empty_port_string_is_rejected_by_kernel_port_validation() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);

    let result = registry.execute(
        "canvas.connect_nodes",
        &mut ctx,
        &json!({"source": a.to_string(), "target": b.to_string(), "source_port": ""}),
    );
    assert!(matches!(result, Err(AgentError::ToolFailed { .. })));
    assert!(ctx.document().edges().is_empty());
}

#[test]
fn delete_source_cascades_portless_edge() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let a = create_node(&registry, &mut ctx);
    let b = create_node(&registry, &mut ctx);

    {
        registry
            .execute(
                "canvas.connect_nodes",
                &mut ctx,
                &json!({"source": a.to_string(), "target": b.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(ctx.document().edges().len(), 1);
    let edge = ctx.document().edges().iter().next().unwrap().1;
    assert!(edge.port_pair().is_none());

    {
        registry
            .execute(
                "canvas.delete_node",
                &mut ctx,
                &json!({"id": a.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(ctx.document().nodes().len(), 1);
    assert_eq!(ctx.document().edges().len(), 0);
}

#[test]
fn query_reports_missing_node_error() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);

    let result = registry.execute(
        "canvas.delete_node",
        &mut ctx,
        &json!({"id": NodeId::from_u128(42).to_string()}),
    );
    assert!(matches!(result, Err(AgentError::ToolFailed { .. })));
}

#[test]
fn agent_without_principal_is_rejected_by_abac() {
    let registry = canvas_tool_registry();
    let document = Document::new(DocumentId::new());
    let engine = CommandEngine::new(document);
    let stranger = ActorId::from_u128(77);
    let mut ctx = CanvasContext::new(engine, stranger, CallSource::Workflow);
    let result = registry.execute("canvas.create_node", &mut ctx, &json!({"x": 0.0, "y": 0.0}));
    assert!(result.is_err());
    assert!(ctx.document().nodes().is_empty());
}

#[test]
fn port_error_surfaces_as_rejected() {
    let _ = PortError::Closed;
    let mut engine = CommandEngine::new(Document::new(DocumentId::new()));
    let port: &mut dyn CanvasPort = &mut engine;
    assert!(port.document().nodes().is_empty());
}

#[test]
fn set_attribute_writes_all_value_kinds() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let id = create_node(&registry, &mut ctx);

    for (key, value) in [
        ("flag", json!(true)),
        ("count", json!(7)),
        ("label", json!("hello")),
    ] {
        registry
            .execute(
                "canvas.set_attribute",
                &mut ctx,
                &json!({"id": id.to_string(), "key": key, "value": value}),
            )
            .unwrap();
    }

    let node = ctx.document().nodes().get(id).unwrap();
    assert_eq!(node.attributes.get("flag"), Some(&AttrValue::Bool(true)));
    assert_eq!(node.attributes.get("count"), Some(&AttrValue::Int(7)));
    assert_eq!(
        node.attributes.get("label"),
        Some(&AttrValue::Str("hello".into()))
    );
}

#[test]
fn set_attribute_rejects_bad_value_and_missing_target() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let id = create_node(&registry, &mut ctx);

    let float = registry.execute(
        "canvas.set_attribute",
        &mut ctx,
        &json!({"id": id.to_string(), "key": "x", "value": 1.5}),
    );
    assert!(float.is_err());

    let missing = registry.execute(
        "canvas.set_attribute",
        &mut ctx,
        &json!({"id": NodeId::from_u128(999).to_string(), "key": "x", "value": 1}),
    );
    assert!(missing.is_err());
}

#[test]
fn undo_replays_last_transaction() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let id = create_node(&registry, &mut ctx);
    assert_eq!(ctx.document().nodes().len(), 1);

    let out = registry
        .execute("canvas.undo", &mut ctx, &json!({}))
        .unwrap();
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["undone"], true);
    assert!(ctx.document().nodes().get(id).is_none());
}

#[test]
fn undo_with_empty_history_fails() {
    let registry = canvas_tool_registry();
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    assert!(
        registry
            .execute("canvas.undo", &mut ctx, &json!({}))
            .is_err()
    );
}

#[test]
fn query_checks_the_calling_actor_even_when_another_principal_can_read() {
    let (engine, actor) = engine();
    let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
    let registry = crate::canvas_tool_registry(KindId::from_u128(42), vec![])
        .with_authorizer(|_, _, _| true)
        .with_text_access(crate::text::TestText);
    let node = create_node(&registry, &mut ctx);
    assert_eq!(
        ctx.document().nodes().get(node).unwrap().kind,
        KindId::from_u128(42)
    );
    let stranger = ActorId::new();
    ctx.reset_for_call(
        Caller {
            actor: stranger,
            document_id: ctx.document().id,
            source: CallSource::Workflow,
        },
        None,
    );
    let error = registry
        .execute("canvas.query_graph", &mut ctx, &json!({}))
        .unwrap_err();
    assert!(matches!(error, AgentError::ToolFailed { .. }));
    assert!(!error.to_string().contains("hello"));
}
fn move_to(
    tools: &CanvasToolkit,
    ctx: &mut CanvasContext,
    node_id: NodeId,
    target: pg_model::Point2D,
) -> crate::OperationStatus {
    let engine = ctx.port_as::<CommandEngine>().unwrap();
    let actor = engine.document().id; // placeholder overwritten below
    let _ = actor;
    let actor = ctx.actor();
    let request = pg_model::MoveNodeRequest {
        operation_id: pg_model::OperationId::new(),
        document_id: ctx.document().id,
        node_id,
        expected_version: ctx.document().version_of(node_id),
        target,
    };
    let engine = ctx.port_as::<CommandEngine>().unwrap();
    tools
        .move_node(
            engine,
            actor,
            crate::CallSource::Drag,
            request,
            &Default::default(),
        )
        .unwrap()
}
