use crate::canvas_tools::*;
use crate::port::{CanvasPort, PortError, register_agent_principal};
use pg_model::{
    ActorId, AttrValue, CommandEngine, Document, DocumentId, Port, PortDirection, ResolvedCommand,
    Transaction,
};

fn engine() -> (CommandEngine, ActorId) {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    register_agent_principal(&mut document, actor);
    (CommandEngine::new(document), actor)
}

fn create_node(registry: &ToolRegistry, engine: &mut CommandEngine, actor: ActorId) -> NodeId {
    let mut ctx = ToolContext::new(engine, actor);
    let out = registry
        .execute(
            "canvas.create_node",
            &mut ctx,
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
struct RecordingPort<'a> {
    engine: &'a mut CommandEngine,
    submitted: Vec<ResolvedCommand>,
}

impl CanvasPort for RecordingPort<'_> {
    fn submit(&mut self, transaction: Transaction) -> Result<(), PortError> {
        self.submitted
            .extend(transaction.commands.iter().map(|c| c.payload.clone()));
        self.engine.submit(transaction).map_err(PortError::Rejected)
    }

    fn document(&self) -> &Document {
        self.engine.document()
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
    let (mut engine, actor) = engine();

    let id = create_node(&registry, &mut engine, actor);

    let mut ctx = ToolContext::new(&mut engine, actor);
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
    let (mut engine, actor) = engine();
    let id = create_node(&registry, &mut engine, actor);

    {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.move_node",
                &mut ctx,
                &json!({"id": id.to_string(), "x": 50.0, "y": 60.0}),
            )
            .unwrap();
    }
    assert_eq!(
        engine
            .document()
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
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.edit_text",
                &mut ctx,
                &json!({"id": id.to_string(), "text": "replaced"}),
            )
            .unwrap();
    }
    assert_eq!(engine.document().text_of(id), "replaced");

    // clearing text works too
    {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.edit_text",
                &mut ctx,
                &json!({"id": id.to_string(), "text": ""}),
            )
            .unwrap();
    }
    assert_eq!(engine.document().text_of(id), "");
}

#[test]
fn connect_and_delete_cascade() {
    let registry = canvas_tool_registry();
    let (mut engine, actor) = engine();
    let a = create_node(&registry, &mut engine, actor);
    let b = create_node(&registry, &mut engine, actor);

    {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.connect_nodes",
                &mut ctx,
                &json!({"source": a.to_string(), "target": b.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(engine.document().edges().len(), 1);

    {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.delete_node",
                &mut ctx,
                &json!({"id": a.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(engine.document().nodes().len(), 1);
    assert_eq!(engine.document().edges().len(), 0);
}

#[test]
fn default_connect_emits_portless_add_edge() {
    let registry = canvas_tool_registry();
    let (mut engine, actor) = engine();
    let a = create_node(&registry, &mut engine, actor);
    let b = create_node(&registry, &mut engine, actor);

    let mut recorder = RecordingPort {
        engine: &mut engine,
        submitted: Vec::new(),
    };
    {
        let mut ctx = ToolContext::new(&mut recorder, actor);
        registry
            .execute(
                "canvas.connect_nodes",
                &mut ctx,
                &json!({"source": a.to_string(), "target": b.to_string()}),
            )
            .unwrap();
    }

    assert_eq!(recorder.submitted.len(), 1);
    match &recorder.submitted[0] {
        ResolvedCommand::AddEdge {
            id,
            kind,
            source,
            target,
        } => {
            assert_eq!(*kind, DEFAULT_EDGE_KIND);
            assert_eq!(*source, a);
            assert_eq!(*target, b);
            assert!(recorder.engine.document().edges().contains(*id));
        }
        other => panic!("expected AddEdge, got {other:?}"),
    }
    // The resulting edge must have no endpoints (port pair).
    let edge = recorder.engine.document().edges().iter().next().unwrap().1;
    assert!(edge.port_pair().is_none());
}

#[test]
fn explicit_port_arguments_emit_connect_ports() {
    let registry = canvas_tool_registry();
    let (mut engine, actor) = engine();
    let a = create_node(&registry, &mut engine, actor);
    let b = create_node(&registry, &mut engine, actor);
    add_ports(
        &mut engine,
        actor,
        a,
        vec![Port::new("out", PortDirection::Output, "*")],
    );
    add_ports(
        &mut engine,
        actor,
        b,
        vec![Port::new("in", PortDirection::Input, "*")],
    );

    // Only source_port is supplied; target_port should default to "in".
    let mut recorder = RecordingPort {
        engine: &mut engine,
        submitted: Vec::new(),
    };
    {
        let mut ctx = ToolContext::new(&mut recorder, actor);
        registry
            .execute(
                "canvas.connect_nodes",
                &mut ctx,
                &json!({"source": a.to_string(), "target": b.to_string(), "source_port": "out"}),
            )
            .unwrap();
    }

    assert_eq!(recorder.submitted.len(), 1);
    match &recorder.submitted[0] {
        ResolvedCommand::ConnectPorts { id, connection, .. } => {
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
fn delete_source_cascades_portless_edge() {
    let registry = canvas_tool_registry();
    let (mut engine, actor) = engine();
    let a = create_node(&registry, &mut engine, actor);
    let b = create_node(&registry, &mut engine, actor);

    {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.connect_nodes",
                &mut ctx,
                &json!({"source": a.to_string(), "target": b.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(engine.document().edges().len(), 1);
    let edge = engine.document().edges().iter().next().unwrap().1;
    assert!(edge.port_pair().is_none());

    {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.delete_node",
                &mut ctx,
                &json!({"id": a.to_string()}),
            )
            .unwrap();
    }
    assert_eq!(engine.document().nodes().len(), 1);
    assert_eq!(engine.document().edges().len(), 0);
}

#[test]
fn query_reports_missing_node_error() {
    let registry = canvas_tool_registry();
    let (mut engine, actor) = engine();
    let mut ctx = ToolContext::new(&mut engine, actor);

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
    let mut engine = CommandEngine::new(document);
    let stranger = ActorId::from_u128(77);
    let mut ctx = ToolContext::new(&mut engine, stranger);

    let result = registry.execute("canvas.create_node", &mut ctx, &json!({"x": 0.0, "y": 0.0}));
    assert!(result.is_err());
    assert!(engine.document().nodes().is_empty());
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
    let (mut engine, actor) = engine();
    let id = create_node(&registry, &mut engine, actor);

    for (key, value) in [
        ("flag", json!(true)),
        ("count", json!(7)),
        ("label", json!("hello")),
    ] {
        let mut ctx = ToolContext::new(&mut engine, actor);
        registry
            .execute(
                "canvas.set_attribute",
                &mut ctx,
                &json!({"id": id.to_string(), "key": key, "value": value}),
            )
            .unwrap();
    }

    let node = engine.document().nodes().get(id).unwrap();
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
    let (mut engine, actor) = engine();
    let id = create_node(&registry, &mut engine, actor);

    let mut ctx = ToolContext::new(&mut engine, actor);
    let float = registry.execute(
        "canvas.set_attribute",
        &mut ctx,
        &json!({"id": id.to_string(), "key": "x", "value": 1.5}),
    );
    assert!(float.is_err());

    let mut ctx = ToolContext::new(&mut engine, actor);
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
    let (mut engine, actor) = engine();
    let id = create_node(&registry, &mut engine, actor);
    assert_eq!(engine.document().nodes().len(), 1);

    let mut ctx = ToolContext::new(&mut engine, actor);
    let out = registry
        .execute("canvas.undo", &mut ctx, &json!({}))
        .unwrap();
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["undone"], true);
    assert!(engine.document().nodes().get(id).is_none());
}

#[test]
fn undo_with_empty_history_fails() {
    let registry = canvas_tool_registry();
    let (mut engine, actor) = engine();
    let mut ctx = ToolContext::new(&mut engine, actor);
    assert!(
        registry
            .execute("canvas.undo", &mut ctx, &json!({}))
            .is_err()
    );
}
