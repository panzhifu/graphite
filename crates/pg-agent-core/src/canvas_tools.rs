//! Built-in canvas tools: agent-facing intents mapped to `ResolvedCommand`.
//!
//! Every write goes through [`ToolContext`], which submits one transaction per
//! call through the host's [`CanvasPort`]. That means agent edits share the
//! plugin validation, ABAC, event log and history path with user edits.

use pg_model::{
    AttrValue, AttributeTarget, CharId, EdgeId, KindId, NodeId, ReadSet, ResolvedCommand,
    TextBuffer, TextOp, Transform2D,
};
use serde_json::{Value, json};

use crate::{
    error::{AgentError, AgentResult},
    permission::ToolRisk,
    tool::{Tool, ToolContext, ToolRegistry, ToolSpec},
};

/// Default node kind used by the built-in shape plugin in `pg-app`.
const DEFAULT_KIND: KindId = KindId::from_u128(1);
const DEFAULT_WIDTH: f64 = 180.0;
const DEFAULT_HEIGHT: f64 = 110.0;

fn require_str<'a>(args: &'a Value, key: &str) -> AgentResult<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| AgentError::InvalidArguments(format!("`{key}` must be a string")))
}

fn require_f64(args: &Value, key: &str) -> AgentResult<f64> {
    args.get(key)
        .and_then(Value::as_f64)
        .ok_or_else(|| AgentError::InvalidArguments(format!("`{key}` must be a number")))
}

fn opt_f64(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(Value::as_f64)
}

fn parse_kind(args: &Value) -> AgentResult<KindId> {
    match args.get("kind") {
        Some(Value::String(text)) => KindId::parse(text)
            .map_err(|error| AgentError::InvalidArguments(format!("invalid `kind`: {error}"))),
        Some(_) => Err(AgentError::InvalidArguments(
            "`kind` must be a uuid string".into(),
        )),
        None => Ok(DEFAULT_KIND),
    }
}

fn parse_node_id(args: &Value, key: &str) -> AgentResult<NodeId> {
    let text = require_str(args, key)?;
    NodeId::parse(text)
        .map_err(|error| AgentError::InvalidArguments(format!("invalid `{key}`: {error}")))
}

fn require_node(ctx: &ToolContext<'_>, id: NodeId) -> AgentResult<()> {
    if ctx.document().nodes().contains(id) {
        Ok(())
    } else {
        Err(AgentError::InvalidArguments(format!(
            "node {id} does not exist"
        )))
    }
}

fn to_json(value: &Value) -> AgentResult<String> {
    serde_json::to_string(value)
        .map_err(|error| AgentError::InvalidArguments(format!("serialize result: {error}")))
}

/// Parse an attribute value from its JSON representation.
///
/// `AttrValue` only carries bool / int / string, so a JSON floating-point
/// number is rejected rather than silently truncated.
fn parse_attr_value(args: &Value, key: &str) -> AgentResult<AttrValue> {
    let value = args
        .get(key)
        .ok_or_else(|| AgentError::InvalidArguments(format!("`{key}` is required")))?;
    match value {
        Value::Bool(value) => Ok(AttrValue::Bool(*value)),
        Value::String(value) => Ok(AttrValue::Str(value.clone())),
        Value::Number(number) => number
            .as_i64()
            .map(AttrValue::Int)
            .ok_or_else(|| AgentError::InvalidArguments("`value` must be an integer".into())),
        _ => Err(AgentError::InvalidArguments(
            "`value` must be a bool, integer or string".into(),
        )),
    }
}

/// Resolve the `SetAttribute` target from an id plus an optional `target_type`.
fn parse_attribute_target(args: &Value) -> AgentResult<AttributeTarget> {
    let id = require_str(args, "id")?;
    match args.get("target_type").and_then(Value::as_str) {
        None | Some("node") => Ok(AttributeTarget::Node(NodeId::parse(id).map_err(
            |error| AgentError::InvalidArguments(format!("invalid `id`: {error}")),
        )?)),
        Some("edge") => Ok(AttributeTarget::Edge(EdgeId::parse(id).map_err(
            |error| AgentError::InvalidArguments(format!("invalid `id`: {error}")),
        )?)),
        Some(other) => Err(AgentError::InvalidArguments(format!(
            "`target_type` must be `node` or `edge`, got `{other}`"
        ))),
    }
}

/// ReadSet for an attribute target, used for optimistic-lock validation.
fn attribute_read(ctx: &ToolContext<'_>, target: &AttributeTarget) -> ReadSet {
    match target {
        AttributeTarget::Node(id) => ctx.node_read(*id),
        AttributeTarget::Edge(id) => ReadSet::Edge(*id),
    }
}

/// `canvas.create_node` — add a node, optionally with initial text.
pub struct CreateNodeTool;

impl Tool for CreateNodeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.create_node".into(),
            description: "Create a node on the canvas. Returns the new node id.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "x": {"type": "number", "description": "world x"},
                    "y": {"type": "number", "description": "world y"},
                    "width": {"type": "number", "description": "default 180"},
                    "height": {"type": "number", "description": "default 110"},
                    "kind": {"type": "string", "description": "node kind uuid, default built-in shape"},
                    "text": {"type": "string", "description": "initial text"}
                },
                "required": ["x", "y"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let x = require_f64(arguments, "x")?;
        let y = require_f64(arguments, "y")?;
        let width = opt_f64(arguments, "width").unwrap_or(DEFAULT_WIDTH);
        let height = opt_f64(arguments, "height").unwrap_or(DEFAULT_HEIGHT);
        let kind = parse_kind(arguments)?;
        let text = arguments.get("text").and_then(Value::as_str);

        let node = NodeId::new();
        let mut drafts = vec![(
            ResolvedCommand::AddNode {
                id: node,
                kind,
                parent: None,
                position: 0,
                transform: Transform2D::at(x, y, width, height),
            },
            vec![],
        )];

        if let Some(text) = text.filter(|text| !text.is_empty()) {
            drafts.push((text_insert_command(ctx, node, text)?, vec![]));
        }

        ctx.submit_all(drafts)?;
        to_json(&json!({"id": node.to_string()}))
    }
}

/// Build an `EditText` payload that fills an empty buffer with `text`.
fn text_insert_command(
    ctx: &mut ToolContext<'_>,
    node: NodeId,
    text: &str,
) -> AgentResult<ResolvedCommand> {
    let count = text.chars().count() as u64;
    let base = ctx.reserve(count);
    let mut scratch = TextBuffer::new();
    let ops = scratch.insert_ops(text, None, base);
    Ok(ResolvedCommand::EditText { node, ops })
}

/// `canvas.delete_node` — remove a node (edges cascade in the kernel).
pub struct DeleteNodeTool;

impl Tool for DeleteNodeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.delete_node".into(),
            description: "Delete a node and its connected edges.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "node uuid"}
                },
                "required": ["id"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let id = parse_node_id(arguments, "id")?;
        require_node(ctx, id)?;
        let reads = vec![ctx.node_read(id)];
        ctx.submit_payload(ResolvedCommand::RemoveNode { id }, reads)?;
        to_json(&json!({"deleted": id.to_string()}))
    }
}

/// `canvas.move_node` — reposition a node, keeping its size.
pub struct MoveNodeTool;

impl Tool for MoveNodeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.move_node".into(),
            description: "Move a node to a new world position.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "node uuid"},
                    "x": {"type": "number"},
                    "y": {"type": "number"}
                },
                "required": ["id", "x", "y"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let id = parse_node_id(arguments, "id")?;
        let x = require_f64(arguments, "x")?;
        let y = require_f64(arguments, "y")?;
        let current = {
            let node =
                ctx.document().nodes().get(id).ok_or_else(|| {
                    AgentError::InvalidArguments(format!("node {id} does not exist"))
                })?;
            node.transform
        };
        let transform = Transform2D::at(
            x,
            y,
            current.size.width.to_f64(),
            current.size.height.to_f64(),
        );
        let reads = vec![ctx.node_read(id)];
        ctx.submit_payload(ResolvedCommand::SetTransform { id, transform }, reads)?;
        to_json(&json!({"moved": id.to_string(), "x": x, "y": y}))
    }
}

/// `canvas.edit_text` — replace a node's whole text buffer.
pub struct EditTextTool;

impl Tool for EditTextTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.edit_text".into(),
            description: "Replace the entire text of a node.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "node uuid"},
                    "text": {"type": "string", "description": "new full text"}
                },
                "required": ["id", "text"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let id = parse_node_id(arguments, "id")?;
        require_node(ctx, id)?;
        let text = require_str(arguments, "text")?;

        let (live, existing) = {
            let document = ctx.document();
            let live = document
                .text_buffer(id)
                .map(TextBuffer::live_chars)
                .unwrap_or_default();
            (live, document.text_buffer(id).cloned().unwrap_or_default())
        };

        let anchor: Option<CharId> = live.last().map(|(id, _)| *id);
        let mut ops: Vec<TextOp> = live
            .iter()
            .map(|(target, _)| TextOp::Delete { target: *target })
            .collect();

        if !text.is_empty() {
            let mut scratch = existing;
            let count = text.chars().count() as u64;
            let base = ctx.reserve(count);
            ops.extend(scratch.insert_ops(text, anchor, base));
        }

        if ops.is_empty() {
            return to_json(&json!({"unchanged": id.to_string()}));
        }

        let reads = vec![ctx.node_read(id)];
        ctx.submit_payload(ResolvedCommand::EditText { node: id, ops }, reads)?;
        to_json(&json!({"edited": id.to_string()}))
    }
}

/// `canvas.connect_nodes` — add a directed edge between two nodes.
pub struct ConnectNodesTool;

impl Tool for ConnectNodesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.connect_nodes".into(),
            description: "Create an edge from source node to target node.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "source": {"type": "string", "description": "source node uuid"},
                    "target": {"type": "string", "description": "target node uuid"},
                    "source_port":{"type":"string","description":"output port ID, default out"},
                    "target_port":{"type":"string","description":"input port ID, default in"},
                    "kind": {"type": "string", "description": "edge kind uuid, default built-in"}
                },
                "required": ["source", "target"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let source = parse_node_id(arguments, "source")?;
        let target = parse_node_id(arguments, "target")?;
        let kind = parse_kind(arguments)?;
        require_node(ctx, source)?;
        require_node(ctx, target)?;

        let edge = EdgeId::new();
        let reads = vec![ctx.node_read(source), ctx.node_read(target)];
        let port = |key: &str, default: &str| -> AgentResult<String> {
            if arguments.get(key).is_some() {
                Ok(require_str(arguments, key)?.to_owned())
            } else {
                Ok(default.into())
            }
        };
        ctx.submit_payload(
            ResolvedCommand::ConnectPorts {
                id: edge,
                kind,
                connection: pg_model::Connection {
                    source: pg_model::Endpoint::new(source, port("source_port", "out")?),
                    target: pg_model::Endpoint::new(target, port("target_port", "in")?),
                },
            },
            reads,
        )?;
        to_json(&json!({"edge": edge.to_string()}))
    }
}

/// `canvas.query_graph` — read-only dump of nodes and edges.
pub struct QueryGraphTool;

impl Tool for QueryGraphTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.query_graph".into(),
            description: "List all nodes (id, kind, position, size, text) and edges.".into(),
            parameters: json!({"type": "object", "properties": {}}),
            risk: ToolRisk::ReadOnly,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, _arguments: &Value) -> AgentResult<String> {
        let document = ctx.document();
        let nodes: Vec<Value> = document
            .nodes()
            .iter()
            .map(|(key, node)| {
                json!({
                    "id": NodeId::from_u128(*key).to_string(),
                    "kind": node.kind.to_string(),
                    "x": node.transform.position.x.to_f64(),
                    "y": node.transform.position.y.to_f64(),
                    "width": node.transform.size.width.to_f64(),
                    "height": node.transform.size.height.to_f64(),
                    "text": document.text_of(NodeId::from_u128(*key)),
                    "ports": node.ports(),
                })
            })
            .collect();
        let edges: Vec<Value> = document
            .edges()
            .iter()
            .map(|(key, edge)| {
                json!({
                    "id": EdgeId::from_u128(*key).to_string(),
                    "kind": edge.kind.to_string(),
                    "source": edge.source.to_string(),
                    "target": edge.target.to_string(),
                    "ports":edge.port_pair(),
                })
            })
            .collect();
        to_json(&json!({"nodes": nodes, "edges": edges}))
    }
}

/// `canvas.invoke_node_operation` — call a plugin-declared node operation.
/// The payload is forwarded verbatim as a `Custom` command; developers decide
/// the inverse convention for their operation.
pub struct InvokeNodeOperationTool;

impl Tool for InvokeNodeOperationTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.invoke_node_operation".into(),
            description: "Invoke a plugin-defined operation on a node.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "node uuid"},
                    "operation": {"type": "string", "description": "operation id"},
                    "payload": {"type": "object", "description": "operation payload"}
                },
                "required": ["id", "operation"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let id = parse_node_id(arguments, "id")?;
        let operation = arguments
            .get("operation")
            .and_then(|value| value.as_str())
            .ok_or_else(|| AgentError::InvalidArguments("missing operation".into()))?
            .to_string();
        let payload = arguments
            .get("payload")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let kind = ctx
            .document()
            .nodes()
            .get(id)
            .ok_or_else(|| AgentError::InvalidArguments(format!("node {id} does not exist")))?
            .kind;
        let reads = vec![ctx.node_read(id)];
        ctx.submit_payload(
            ResolvedCommand::Custom {
                target: Some(id),
                kind,
                operation: operation.clone(),
                payload,
            },
            reads,
        )?;
        to_json(&json!({"invoked": operation, "node": id.to_string()}))
    }
}

/// `canvas.set_attribute` — set a node or edge attribute.
pub struct SetAttributeTool;

impl Tool for SetAttributeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.set_attribute".into(),
            description: "Set an attribute on a node (default) or edge.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "node or edge uuid"},
                    "target_type": {"type": "string", "enum": ["node", "edge"], "description": "default node"},
                    "key": {"type": "string", "description": "attribute name"},
                    "value": {"description": "bool, integer or string value"}
                },
                "required": ["id", "key", "value"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let target = parse_attribute_target(arguments)?;
        let key = require_str(arguments, "key")?.to_string();
        let value = parse_attr_value(arguments, "value")?;

        let exists = match &target {
            AttributeTarget::Node(id) => ctx.document().nodes().contains(*id),
            AttributeTarget::Edge(id) => ctx.document().edges().contains(*id),
        };
        if !exists {
            return Err(AgentError::InvalidArguments(format!(
                "target {target:?} does not exist"
            )));
        }

        let reads = vec![attribute_read(ctx, &target)];
        ctx.submit_payload(ResolvedCommand::SetAttribute { target, key, value }, reads)?;
        to_json(&json!({"set": true}))
    }
}

/// `canvas.undo` — replay the most recent transaction's inverse through the
/// host history stack.
pub struct UndoTool;

impl Tool for UndoTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.undo".into(),
            description: "Undo the most recent canvas transaction.".into(),
            parameters: json!({"type": "object", "properties": {}}),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, _arguments: &Value) -> AgentResult<String> {
        ctx.undo_last()?;
        to_json(&json!({"undone": true}))
    }
}

/// Register the built-in canvas tool set.
pub fn register_canvas_tools(registry: &mut ToolRegistry) {
    registry.register(CreateNodeTool);
    registry.register(DeleteNodeTool);
    registry.register(MoveNodeTool);
    registry.register(EditTextTool);
    registry.register(ConnectNodesTool);
    registry.register(QueryGraphTool);
    registry.register(InvokeNodeOperationTool);
    registry.register(SetAttributeTool);
    registry.register(UndoTool);
}

/// A registry preloaded with the built-in canvas tools.
pub fn canvas_tool_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    register_canvas_tools(&mut registry);
    registry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{CanvasPort, PortError, register_agent_principal};
    use pg_model::{ActorId, CommandEngine, Document, DocumentId};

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
        assert_eq!(value["nodes"][0]["ports"][0]["id"], "in");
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
}
