//! Built-in canvas tools: agent-facing intents mapped to `ResolvedCommand`.
//!
//! Every write goes through [`ToolContext`], which submits one transaction per
//! call through the host's [`CanvasPort`]. That means agent edits share the
//! plugin validation, ABAC, event log and history path with user edits.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};

use super::tool::{Tool, ToolContext, ToolRegistry};
use pg_model::{
    AttrValue, AttributeTarget, CharId, DEFAULT_EDGE_KIND, EdgeId, KindId, MOVE_NODE,
    MoveNodeOutcome, MoveNodeRequest, NodeId, OperationId, Point2D, ReadSet, ResolvedCommand,
    TextBuffer, TextOp, Transform2D, plan_move_node,
};
use serde_json::{Value, json};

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

fn parse_kind(args: &Value, default_kind: KindId) -> AgentResult<KindId> {
    match args.get("kind") {
        Some(Value::String(text)) => KindId::parse(text)
            .map_err(|error| AgentError::InvalidArguments(format!("invalid `kind`: {error}"))),
        Some(_) => Err(AgentError::InvalidArguments(
            "`kind` must be a uuid string".into(),
        )),
        None => Ok(default_kind),
    }
}

fn parse_edge_kind(args: &Value) -> AgentResult<KindId> {
    match args.get("kind") {
        Some(Value::String(text)) => KindId::parse(text)
            .map_err(|error| AgentError::InvalidArguments(format!("invalid `kind`: {error}"))),
        Some(_) => Err(AgentError::InvalidArguments(
            "`kind` must be a uuid string".into(),
        )),
        None => Ok(DEFAULT_EDGE_KIND),
    }
}

fn parse_node_id(args: &Value, key: &str) -> AgentResult<NodeId> {
    let text = require_str(args, key)?;
    NodeId::parse(text)
        .map_err(|error| AgentError::InvalidArguments(format!("invalid `{key}`: {error}")))
}

fn require_node<'a>(ctx: &'a ToolContext<'_>, id: NodeId) -> AgentResult<&'a pg_model::Node> {
    ctx.document()
        .nodes()
        .get(id)
        .ok_or_else(|| AgentError::InvalidArguments(format!("node {id} does not exist")))
}

fn attribute_text<'a>(node: &'a pg_model::Node, key: &str) -> &'a str {
    node.attributes
        .get(key)
        .and_then(AttrValue::as_str)
        .unwrap_or_default()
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
struct CreateNodeTool {
    default_kind: KindId,
}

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
                    "kind": {"type": "string", "description": "node kind uuid, default chosen by host"},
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
        let kind = parse_kind(arguments, self.default_kind)?;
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
            let command = match ctx.text_attribute(kind) {
                Some(key) => set_text_attribute(node, key, text),
                None => text_insert_command(ctx, node, text),
            };
            drafts.push((command, vec![]));
        }

        ctx.submit_all(drafts)?;
        to_json(&json!({"id": node.to_string()}))
    }
}

fn set_text_attribute(id: NodeId, key: &str, text: &str) -> ResolvedCommand {
    ResolvedCommand::SetAttribute {
        target: AttributeTarget::Node(id),
        key: key.into(),
        value: AttrValue::Str(text.into()),
    }
}

fn text_insert_command(ctx: &mut ToolContext<'_>, node: NodeId, text: &str) -> ResolvedCommand {
    let count = text.chars().count() as u64;
    let base = ctx.reserve(count);
    let mut scratch = TextBuffer::new();
    let ops = scratch.insert_ops(text, None, base);
    ResolvedCommand::EditText { node, ops }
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
            name: MOVE_NODE.into(),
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
        let request = {
            let document = ctx.document();
            MoveNodeRequest {
                operation_id: OperationId::new(),
                document_id: document.id,
                node_id: id,
                expected_version: document.version_of(id),
                target: Point2D::from_f64(x, y),
            }
        };
        let outcome = {
            let document = ctx.document();
            plan_move_node(document, ctx.actor(), request)
        };
        match outcome {
            Ok(MoveNodeOutcome::Planned(plan)) => {
                let plan = *plan;
                ctx.submit_payload(plan.command, vec![plan.read_set])?;
                to_json(&json!({"moved": id.to_string(), "x": x, "y": y}))
            }
            Ok(MoveNodeOutcome::Unchanged { .. }) => to_json(&json!({"unchanged": id.to_string()})),
            Err(error) => Err(AgentError::ToolFailed {
                name: MOVE_NODE.into(),
                message: error.to_string(),
            }),
        }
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
        let node = require_node(ctx, id)?;
        let text = require_str(arguments, "text")?;
        if let Some(key) = ctx.text_attribute(node.kind) {
            if attribute_text(node, key) == text {
                return to_json(&json!({"unchanged": id.to_string()}));
            }
            ctx.submit_payload(set_text_attribute(id, key, text), vec![ctx.node_read(id)])?;
            return to_json(&json!({"edited": id.to_string()}));
        }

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

/// Normalize `canvas.connect_nodes` arguments without touching the canvas.
///
/// This is the single source of truth shared by the command preview and the
/// tool execution. It validates node ids, edge kind and optional port strings,
/// and fills the conventional `out` / `in` port when only one side is given.
/// Ordinary edges keep both port fields absent.
pub fn preview_connect_nodes_arguments(arguments: &Value) -> AgentResult<Value> {
    let source = parse_node_id(arguments, "source")?;
    let target = parse_node_id(arguments, "target")?;
    let kind = parse_edge_kind(arguments)?;
    let source_port = arguments.get("source_port");
    let target_port = arguments.get("target_port");

    // Validate port types before constructing any output; preview must fail
    // for exactly the same bad arguments that execution rejects.
    let port = |value: Option<&Value>, default: &str| -> AgentResult<Option<String>> {
        match value {
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(AgentError::InvalidArguments(
                "port IDs must be strings".into(),
            )),
            None if source_port.is_some() || target_port.is_some() => Ok(Some(default.into())),
            None => Ok(None),
        }
    };
    let normalized_source_port = port(source_port, "out")?;
    let normalized_target_port = port(target_port, "in")?;

    let mut result = json!({
        "source": source.to_string(),
        "target": target.to_string(),
        "kind": kind.to_string(),
    });
    if let Some(port) = normalized_source_port {
        result["source_port"] = Value::String(port);
    }
    if let Some(port) = normalized_target_port {
        result["target_port"] = Value::String(port);
    }
    Ok(result)
}

/// `canvas.connect_nodes` — add a directed edge between two nodes.
///
/// By default this creates an ordinary portless edge with `DEFAULT_EDGE_KIND`.
/// Pass `kind` to override the edge kind. If either port argument is provided,
/// the connection is built as a port edge instead (with the conventional
/// `out`/`in` defaults applied to the missing side).
pub struct ConnectNodesTool;

impl Tool for ConnectNodesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "canvas.connect_nodes".into(),
            description: "Create an edge from source node to target node. By default creates a portless edge; pass `kind` to override the edge kind, or source_port/target_port for a port connection.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "source": {"type": "string", "description": "source node uuid"},
                    "target": {"type": "string", "description": "target node uuid"},
                    "source_port": {"type": "string", "description": "output port ID; defaults to `out` when target_port is specified"},
                    "target_port": {"type": "string", "description": "input port ID; defaults to `in` when source_port is specified"},
                    "kind": {"type": "string", "description": "edge kind uuid, default built-in edge kind"}
                },
                "required": ["source", "target"]
            }),
            risk: ToolRisk::Write,
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
        let normalized = preview_connect_nodes_arguments(arguments)?;
        let source = parse_node_id(&normalized, "source")?;
        let target = parse_node_id(&normalized, "target")?;
        let kind = parse_edge_kind(&normalized)?;
        require_node(ctx, source)?;
        require_node(ctx, target)?;

        let edge = EdgeId::new();
        let reads = vec![ctx.node_read(source), ctx.node_read(target)];

        let source_port = normalized.get("source_port").and_then(Value::as_str);
        let target_port = normalized.get("target_port").and_then(Value::as_str);
        if source_port.is_none() && target_port.is_none() {
            // No port arguments: create an ordinary portless edge.
            ctx.submit_payload(
                ResolvedCommand::AddEdge {
                    id: edge,
                    kind,
                    source,
                    target,
                },
                reads,
            )?;
        } else {
            // At least one port argument: use the port connection model,
            // filling in the conventional defaults for the missing side.
            ctx.submit_payload(
                ResolvedCommand::ConnectPorts {
                    id: edge,
                    kind,
                    connection: pg_model::Connection {
                        source: pg_model::Endpoint::new(source, source_port.unwrap_or("out")),
                        target: pg_model::Endpoint::new(target, target_port.unwrap_or("in")),
                    },
                },
                reads,
            )?;
        }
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
        let readable = document
            .principals()
            .get(&ctx.actor().get().as_u128())
            .is_some_and(|actor| {
                document.nodes().iter().all(|(key, _)| {
                    document.can(actor, pg_model::Action::Read, NodeId::from_u128(*key))
                })
            });
        if !readable {
            return Err(AgentError::ToolFailed {
                name: self.spec().name,
                message: "当前文档未授权 Agent 读取全部节点".into(),
            });
        }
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
                    "text": match ctx.text_attribute(node.kind) {
                        Some(field) => attribute_text(node,field).to_owned(),
                        None => document.text_of(NodeId::from_u128(*key)),
                    },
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

pub(super) fn register_canvas_tools(registry: &mut ToolRegistry, default_kind: KindId) {
    registry.register(CreateNodeTool { default_kind });
    registry.register(DeleteNodeTool);
    registry.register(MoveNodeTool);
    registry.register(EditTextTool);
    registry.register(ConnectNodesTool);
    registry.register(QueryGraphTool);
    registry.register(InvokeNodeOperationTool);
    registry.register(SetAttributeTool);
    registry.register(UndoTool);
}

#[cfg(test)]
pub fn canvas_tool_registry() -> ToolRegistry {
    crate::canvas_tool_registry(KindId::from_u128(1), vec![])
}

#[cfg(test)]
#[path = "canvas_tools_tests.rs"]
mod tests;
