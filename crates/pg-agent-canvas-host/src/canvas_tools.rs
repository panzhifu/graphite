//! Built-in canvas tools: agent-facing intents mapped to `ResolvedCommand`.
//!
//! Every write goes through [`CanvasContext`], which submits one transaction per
//! call through the host's [`CanvasPort`]. That means agent edits share the
//! plugin validation, ABAC, event log and history path with user edits.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};

use crate::toolkit::CanvasToolkit;
use crate::{CallSource, Caller, CanvasContext};
use pg_model::{
    AttrValue, AttributeTarget, DEFAULT_EDGE_KIND, EdgeId, KindId, NodeId, ReadSet,
    ResolvedCommand, Transform2D,
};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const DEFAULT_WIDTH: f64 = 180.0;
const DEFAULT_HEIGHT: f64 = 110.0;

fn require_str<'a>(args: &'a Value, key: &str) -> AgentResult<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| AgentError::InvalidArguments(format!("`{key}` must be a string")))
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

fn require_node(ctx: &CanvasContext, id: NodeId) -> AgentResult<&pg_model::Node> {
    ctx.document()
        .nodes()
        .get(id)
        .ok_or_else(|| AgentError::InvalidArguments(format!("node {id} does not exist")))
}

/// Parse an attribute value from its JSON representation.
///
/// `AttrValue` only carries bool / int / string, so a JSON floating-point
/// number is rejected rather than silently truncated.
/// Resolve the `SetAttribute` target from an id plus an optional `target_type`.
/// ReadSet for an attribute target, used for optimistic-lock validation.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateNodeArgs {
    #[schemars(description = "world x")]
    x: f64,
    #[schemars(description = "world y")]
    y: f64,
    #[schemars(description = "default 180")]
    #[serde(default)]
    width: Option<f64>,
    #[schemars(description = "default 110")]
    #[serde(default)]
    height: Option<f64>,
    #[schemars(description = "node kind uuid, default chosen by host")]
    #[serde(default)]
    #[schemars(with = "String")]
    kind: Option<String>,
    #[schemars(description = "initial text")]
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteNodeArgs {
    #[schemars(description = "node uuid")]
    id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditTextArgs {
    #[schemars(description = "node uuid")]
    id: String,
    #[schemars(description = "new full text")]
    text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectNodesArgs {
    #[schemars(description = "source node uuid")]
    source: String,
    #[schemars(description = "target node uuid")]
    target: String,
    #[schemars(description = "output port ID; defaults to `out` when target_port is specified")]
    #[serde(default)]
    #[schemars(with = "String")]
    source_port: Option<String>,
    #[schemars(description = "input port ID; defaults to `in` when source_port is specified")]
    #[serde(default)]
    #[schemars(with = "String")]
    target_port: Option<String>,
    #[schemars(description = "edge kind uuid, default built-in edge kind")]
    #[serde(default)]
    #[schemars(with = "String")]
    kind: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InvokeNodeOperationArgs {
    #[schemars(description = "node uuid")]
    id: String,
    #[schemars(description = "operation id")]
    operation: String,
    #[schemars(description = "operation payload")]
    #[serde(default)]
    payload: Option<Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAttributeArgs {
    #[schemars(description = "node or edge uuid")]
    id: String,
    #[schemars(description = "default node", rename = "target_type")]
    #[serde(default, rename = "target_type")]
    #[schemars(with = "String")]
    target_type: Option<String>,
    #[schemars(description = "attribute name")]
    key: String,
    #[schemars(description = "bool, integer or string value")]
    value: Value,
}

fn attribute_read(ctx: &CanvasContext, target: &AttributeTarget) -> ReadSet {
    match target {
        AttributeTarget::Node(id) => ctx.node_read(*id),
        AttributeTarget::Edge(id) => ReadSet::Edge(*id),
    }
}

fn typed_node_id(text: &str, key: &str) -> AgentResult<NodeId> {
    NodeId::parse(text)
        .map_err(|error| AgentError::InvalidArguments(format!("invalid `{key}`: {error}")))
}

fn typed_kind(kind: Option<&str>, default: KindId) -> AgentResult<KindId> {
    match kind {
        Some(text) => KindId::parse(text)
            .map_err(|error| AgentError::InvalidArguments(format!("invalid `kind`: {error}"))),
        None => Ok(default),
    }
}

fn typed_attr_value(value: &Value) -> AgentResult<AttrValue> {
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

/// `canvas.create_node` — add a node, optionally with initial text.
struct CreateNodeTool {
    default_kind: KindId,
}

impl Tool<CanvasContext> for CreateNodeTool {
    type Args = CreateNodeArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.create_node"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Create a node on the canvas. Returns the new node id.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        args: CreateNodeArgs,
    ) -> AgentResult<ToolOutput> {
        let width = args.width.unwrap_or(DEFAULT_WIDTH);
        let height = args.height.unwrap_or(DEFAULT_HEIGHT);
        let kind = typed_kind(args.kind.as_deref(), self.default_kind)?;
        let node = NodeId::new();
        let mut drafts = vec![(
            ResolvedCommand::AddNode {
                id: node,
                kind,
                parent: None,
                position: 0,
                transform: Transform2D::at(args.x, args.y, width, height),
            },
            vec![],
        )];
        if let Some(text) = args.text.filter(|text| !text.is_empty())
            && let Some(command) = ctx.plan_text(node, kind, &text)?
        {
            drafts.push((command, vec![]));
        }
        ctx.submit_all(drafts)?;
        Ok(ToolOutput::json(json!({"id": node.to_string()})))
    }
}

/// `canvas.delete_node` — remove a node (edges cascade in the kernel).
pub struct DeleteNodeTool;

impl Tool<CanvasContext> for DeleteNodeTool {
    type Args = DeleteNodeArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.delete_node"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Delete a node and its connected edges.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        args: DeleteNodeArgs,
    ) -> AgentResult<ToolOutput> {
        let id = typed_node_id(&args.id, "id")?;
        require_node(ctx, id)?;
        let reads = vec![ctx.node_read(id)];
        ctx.submit_payload(ResolvedCommand::RemoveNode { id }, reads)?;
        Ok(ToolOutput::json(json!({"deleted": id.to_string()})))
    }
}

/// `canvas.edit_text` — replace a node's whole text buffer.
pub struct EditTextTool;

impl Tool<CanvasContext> for EditTextTool {
    type Args = EditTextArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.edit_text"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Replace the entire text of a node.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        args: EditTextArgs,
    ) -> AgentResult<ToolOutput> {
        let id = typed_node_id(&args.id, "id")?;
        let node = require_node(ctx, id)?;
        let kind = node.kind;
        let Some(command) = ctx.plan_text(id, kind, &args.text)? else {
            return Ok(ToolOutput::json(json!({"unchanged": id.to_string()})));
        };
        ctx.submit_payload(command, vec![ctx.node_read(id)])?;
        Ok(ToolOutput::json(json!({"edited": id.to_string()})))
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

impl Tool<CanvasContext> for ConnectNodesTool {
    type Args = ConnectNodesArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.connect_nodes"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Create an edge from source node to target node. By default creates a portless edge; pass `kind` to override the edge kind, or source_port/target_port for a port connection.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        args: ConnectNodesArgs,
    ) -> AgentResult<ToolOutput> {
        let source = typed_node_id(&args.source, "source")?;
        let target = typed_node_id(&args.target, "target")?;
        let kind = typed_kind(args.kind.as_deref(), DEFAULT_EDGE_KIND)?;
        require_node(ctx, source)?;
        require_node(ctx, target)?;
        let edge = EdgeId::new();
        let reads = vec![ctx.node_read(source), ctx.node_read(target)];
        let source_port = args.source_port.as_deref();
        let target_port = args.target_port.as_deref();
        if source_port.is_none() && target_port.is_none() {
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
        Ok(ToolOutput::json(json!({"edge": edge.to_string()})))
    }
}

/// `canvas.query_graph` — read-only dump of nodes and edges.
pub struct QueryGraphTool;

impl Tool<CanvasContext> for QueryGraphTool {
    type Args = EmptyArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.query_graph"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Read document_id, node IDs, versions, positions, sizes, permitted text and edges.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.read").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        _args: EmptyArgs,
    ) -> AgentResult<ToolOutput> {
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
                name: self.name().into(),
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
                    "version": document.version_of(NodeId::from_u128(*key)),
                    "text": ctx.read_text(NodeId::from_u128(*key), node.kind),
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
                    "ports": edge.port_pair(),
                })
            })
            .collect();
        Ok(ToolOutput::json(
            json!({"document_id": document.id, "nodes": nodes, "edges": edges}),
        ))
    }
}

/// `canvas.invoke_node_operation` — call a plugin-declared node operation.
/// The payload is forwarded verbatim as a `Custom` command; developers decide
/// the inverse convention for their operation.
pub struct InvokeNodeOperationTool;

impl Tool<CanvasContext> for InvokeNodeOperationTool {
    type Args = InvokeNodeOperationArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.invoke_node_operation"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Invoke a plugin-defined operation on a node.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        args: InvokeNodeOperationArgs,
    ) -> AgentResult<ToolOutput> {
        let id = typed_node_id(&args.id, "id")?;
        let payload = args.payload.unwrap_or_else(|| json!({}));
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
                operation: args.operation.clone(),
                payload,
            },
            reads,
        )?;
        Ok(ToolOutput::json(
            json!({"invoked": args.operation, "node": id.to_string()}),
        ))
    }
}

/// `canvas.set_attribute` — set a node or edge attribute.
pub struct SetAttributeTool;

impl Tool<CanvasContext> for SetAttributeTool {
    type Args = SetAttributeArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.set_attribute"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Set an attribute on a node (default) or edge.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        args: SetAttributeArgs,
    ) -> AgentResult<ToolOutput> {
        let target =
            match args.target_type.as_deref().unwrap_or("node") {
                "node" => AttributeTarget::Node(typed_node_id(&args.id, "id")?),
                "edge" => AttributeTarget::Edge(EdgeId::parse(&args.id).map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid `id`: {error}"))
                })?),
                other => {
                    return Err(AgentError::InvalidArguments(format!(
                        "`target_type` must be `node` or `edge`, got `{other}`"
                    )));
                }
            };
        let value = typed_attr_value(&args.value)?;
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
        ctx.submit_payload(
            ResolvedCommand::SetAttribute {
                target,
                key: args.key,
                value,
            },
            reads,
        )?;
        Ok(ToolOutput::json(json!({"set": true})))
    }
}

/// `canvas.undo` — replay the most recent transaction's inverse through the
/// host history stack.
pub struct UndoTool;

impl Tool<CanvasContext> for UndoTool {
    type Args = EmptyArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "canvas.undo"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Undo the most recent canvas transaction.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        _args: EmptyArgs,
    ) -> AgentResult<ToolOutput> {
        ctx.undo_last()?;
        Ok(ToolOutput::json(json!({"undone": true})))
    }
}

pub(super) fn register_canvas_tools(registry: &mut CanvasToolkit, default_kind: KindId) {
    registry.register(CreateNodeTool { default_kind });
    registry.register(DeleteNodeTool);
    registry.register_move();
    let services = registry.services.clone();
    let _ = registry.register_conditional(EditTextTool, move |_| services.has_text());
    registry.register(ConnectNodesTool);
    registry.register(QueryGraphTool);
    let services = registry.services.clone();
    let _ = registry.register_conditional(InvokeNodeOperationTool, move |caller: &Caller| {
        caller.source != CallSource::Child && services.any_plugin_enabled()
    });
    registry.register(SetAttributeTool);
    registry.register(UndoTool);
}

#[cfg(test)]
pub fn canvas_tool_registry() -> CanvasToolkit {
    crate::canvas_tool_registry(KindId::from_u128(1), vec![])
        .with_authorizer(|_, _, _| true)
        .with_text_access(crate::text::TestText)
}

#[cfg(test)]
#[path = "canvas_tools_tests.rs"]
mod tests;
