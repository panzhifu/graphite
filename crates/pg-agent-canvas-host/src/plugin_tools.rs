//! Agent tools derived from `pg_model::AgentToolDescriptor` declarations.

use crate::toolkit::{CanvasToolkit, plugin_spec};
use crate::{CallSource, Caller, CanvasContext};
use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_model::{AgentToolDescriptor, KindId, NodeId, ResolvedCommand};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Value, json};

pub(crate) fn risk_from_str(value: &str) -> ToolRisk {
    match value {
        "read" => ToolRisk::ReadOnly,
        "write" => ToolRisk::Write,
        "network" => ToolRisk::Network,
        "shell" => ToolRisk::Shell,
        _ => ToolRisk::Unknown,
    }
}

pub struct PluginTool {
    descriptor: AgentToolDescriptor,
}

impl PluginTool {
    pub fn new(descriptor: AgentToolDescriptor) -> Self {
        Self { descriptor }
    }

    pub fn descriptor(&self) -> &AgentToolDescriptor {
        &self.descriptor
    }
}

impl Tool<CanvasContext> for PluginTool {
    fn spec(&self) -> ToolSpec {
        plugin_spec(&self.descriptor)
    }

    fn capability(&self) -> Option<ToolCapability> {
        let capability = if risk_from_str(&self.descriptor.risk) == ToolRisk::ReadOnly {
            "canvas.read"
        } else {
            "canvas.write"
        };
        ToolCapability::parse(capability).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let target =
            match arguments.get("id") {
                None => None,
                Some(Value::String(text)) => Some(NodeId::parse(text).map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid `id`: {error}"))
                })?),
                Some(_) => {
                    return Err(AgentError::InvalidArguments(
                        "`id` must be a uuid string".into(),
                    ));
                }
            };

        let kind = match self.descriptor.kind {
            Some(kind) => kind,
            None => match arguments.get("kind") {
                Some(Value::String(text)) => KindId::parse(text).map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid `kind`: {error}"))
                })?,
                Some(_) => {
                    return Err(AgentError::InvalidArguments(
                        "`kind` must be a uuid string".into(),
                    ));
                }
                None => {
                    return Err(AgentError::InvalidArguments(
                        "`kind` is required by this tool".into(),
                    ));
                }
            },
        };

        if let Some(id) = target
            && ctx
                .document()
                .nodes()
                .get(id)
                .is_none_or(|node| node.kind != kind)
        {
            return Err(AgentError::InvalidArguments("invalid plugin target".into()));
        }
        let payload = arguments.get("payload").cloned().unwrap_or(Value::Null);
        let reads = match target {
            Some(id) => vec![ctx.node_read(id)],
            None => Vec::new(),
        };
        ctx.submit_payload(
            ResolvedCommand::Custom {
                target,
                kind,
                operation: self.descriptor.operation.clone(),
                payload,
            },
            reads,
        )?;

        serde_json::to_string(&json!({
            "ok": true,
            "plugin": self.descriptor.plugin_id,
            "operation": self.descriptor.operation,
        }))
        .map_err(|error| AgentError::InvalidArguments(format!("serialize result: {error}")))
    }
}

pub(super) fn register_plugin_tools(
    toolkit: &mut CanvasToolkit,
    descriptors: Vec<AgentToolDescriptor>,
) {
    for descriptor in descriptors {
        let tool = PluginTool::new(descriptor);
        let services = toolkit.services.clone();
        let descriptor = tool.descriptor().clone();
        let gate_descriptor = descriptor.clone();
        if toolkit
            .register_conditional(tool, move |caller: &Caller| {
                caller.source != CallSource::Child && services.plugin_allowed(&gate_descriptor)
            })
            .is_err()
        {
            log::warn!(target: "pg_agent_canvas_host::plugin_tools", "ignoring duplicate tool registration");
        } else {
            toolkit.services.push_plugin(&descriptor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::canvas_tools::canvas_tool_registry;
    use super::super::port::register_agent_principal;
    use super::*;
    use crate::CanvasContext;
    use pg_model::{ActorId, CommandEngine, Document, DocumentId, Event, ResolvedCommand};
    use pg_tool_runtime::ToolCall;
    use serde_json::json;

    fn descriptor(kind: Option<KindId>, risk: &str) -> AgentToolDescriptor {
        AgentToolDescriptor {
            plugin_id: "outline".into(),
            id: "plugin.outline.rename".into(),
            label: "Rename".into(),
            description: "Rename a node".into(),
            parameters: json!({"type": "object"}),
            kind,
            operation: "rename".into(),
            risk: risk.into(),
        }
    }

    fn engine() -> (CommandEngine, ActorId) {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        register_agent_principal(&mut document, actor);
        (CommandEngine::new(document), actor)
    }

    fn create_node(ctx: &mut CanvasContext) -> (String, KindId) {
        let registry = canvas_tool_registry();
        let output = registry
            .execute(
                "canvas.create_node",
                ctx,
                &json!({"x": 1.0, "y": 2.0, "text": "n"}),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        let id = value["id"].as_str().unwrap().to_string();
        let kind = KindId::from_u128(1);
        (id, kind)
    }

    fn custom_events(ctx: &CanvasContext) -> Vec<Event> {
        ctx.document()
            .event_log()
            .entries()
            .iter()
            .filter(|event| matches!(event.payload, ResolvedCommand::Custom { .. }))
            .cloned()
            .collect()
    }

    fn call() -> (pg_agent_core::CancellationToken, ToolCall<'static>) {
        // Call metadata tied to a leaked default token for direct tool tests.
        let token = Box::leak(Box::new(pg_agent_core::CancellationToken::default()));
        (
            pg_agent_core::CancellationToken::default(),
            ToolCall::new("s", "c", token),
        )
    }

    #[test]
    fn spec_maps_fields_and_risk() {
        for (text, expected) in [
            ("read", ToolRisk::ReadOnly),
            ("write", ToolRisk::Write),
            ("network", ToolRisk::Network),
            ("shell", ToolRisk::Shell),
            ("other", ToolRisk::Unknown),
        ] {
            let tool = PluginTool::new(descriptor(None, text));
            let spec = tool.spec();
            assert_eq!(spec.name, "plugin.outline.rename");
            assert_eq!(spec.description, "Rename a node");
            assert_eq!(spec.parameters, json!({"type": "object"}));
            assert_eq!(spec.risk, expected);
        }
    }

    #[test]
    fn executes_custom_command_with_target_and_descriptor_kind() {
        let (engine, actor) = engine();
        let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
        let (id, kind) = create_node(&mut ctx);
        let tool = PluginTool::new(descriptor(Some(kind), "write"));
        let (_, call) = call();
        let output = tool
            .execute(
                &mut ctx,
                &call,
                &json!({"id": id, "payload": {"name": "new"}}),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            json!({"ok": true, "plugin": "outline", "operation": "rename"})
        );
        let events = custom_events(&ctx);
        assert_eq!(events.len(), 1);
        match &events[0].payload {
            ResolvedCommand::Custom {
                target,
                kind: actual_kind,
                operation,
                payload,
            } => {
                assert_eq!(target.unwrap().to_string(), id);
                assert_eq!(*actual_kind, kind);
                assert_eq!(operation, "rename");
                assert_eq!(*payload, json!({"name": "new"}));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn executes_custom_command_without_target_using_argument_kind() {
        let (engine, actor) = engine();
        let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
        let kind = KindId::from_u128(7);
        let tool = PluginTool::new(descriptor(None, "network"));
        let (_, call) = call();
        tool.execute(
            &mut ctx,
            &call,
            &json!({"kind": kind.to_string(), "payload": {"q": 1}}),
        )
        .unwrap();
        let events = custom_events(&ctx);
        assert_eq!(events.len(), 1);
        match &events[0].payload {
            ResolvedCommand::Custom {
                target,
                kind: actual_kind,
                payload,
                ..
            } => {
                assert!(target.is_none());
                assert_eq!(*actual_kind, kind);
                assert_eq!(*payload, json!({"q": 1}));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn missing_payload_defaults_to_null() {
        let (engine, actor) = engine();
        let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
        let kind = KindId::from_u128(7);
        let tool = PluginTool::new(descriptor(None, "read"));
        let (_, call) = call();
        tool.execute(&mut ctx, &call, &json!({"kind": kind.to_string()}))
            .unwrap();
        let events = custom_events(&ctx);
        match &events[0].payload {
            ResolvedCommand::Custom { payload, .. } => assert_eq!(*payload, Value::Null),
            _ => unreachable!(),
        }
    }

    #[test]
    fn validates_arguments_at_boundary() {
        let (engine, actor) = engine();
        let mut ctx = CanvasContext::new(engine, actor, CallSource::Workflow);
        let tool = PluginTool::new(descriptor(None, "write"));
        let (_, call) = call();
        assert!(matches!(
            tool.execute(&mut ctx, &call, &json!({"id": "not-a-uuid"})),
            Err(AgentError::InvalidArguments(_))
        ));
        assert!(matches!(
            tool.execute(&mut ctx, &call, &json!({})),
            Err(AgentError::InvalidArguments(_))
        ));
        assert!(matches!(
            tool.execute(&mut ctx, &call, &json!({"kind": 5})),
            Err(AgentError::InvalidArguments(_))
        ));
    }

    #[test]
    fn register_plugin_tools_uses_descriptor_ids() {
        let mut registry = CanvasToolkit::new();
        registry.register_plugins(vec![descriptor(None, "read")]);
        assert!(registry.contains("plugin.outline.rename"));
        assert_eq!(
            registry.risk("plugin.outline.rename"),
            Some(ToolRisk::ReadOnly)
        );
    }
}
