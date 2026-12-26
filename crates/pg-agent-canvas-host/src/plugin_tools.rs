//! Agent tools derived from `pg_model::AgentToolDescriptor` declarations.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};

use crate::{Tool, ToolContext, ToolRegistry};
use pg_model::{AgentToolDescriptor, KindId, NodeId, ResolvedCommand};
use serde_json::{Value, json};

fn risk_from_str(value: &str) -> ToolRisk {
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
}

impl Tool for PluginTool {
    fn plugin_descriptor(&self) -> Option<&AgentToolDescriptor> {
        Some(&self.descriptor)
    }
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.descriptor.id.clone(),
            description: self.descriptor.description.clone(),
            parameters: self.descriptor.parameters.clone(),
            risk: risk_from_str(&self.descriptor.risk),
        }
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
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

pub fn register_plugin_tools(registry: &mut ToolRegistry, descriptors: Vec<AgentToolDescriptor>) {
    for descriptor in descriptors {
        let tool = PluginTool::new(descriptor);

        if !registry.register_unique(tool) {
            log::warn!(target: "pg_agent_canvas_host::plugin_tools", "ignoring duplicate tool registration");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::canvas_tools::canvas_tool_registry;
    use super::super::port::register_agent_principal;
    use super::*;
    use crate::ToolRegistry;
    use pg_model::{ActorId, CommandEngine, Document, DocumentId, Event, ResolvedCommand};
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

    fn create_node(engine: &mut CommandEngine, actor: ActorId) -> (String, KindId) {
        let registry = canvas_tool_registry();
        let mut ctx = ToolContext::new(engine, actor);
        let output = registry
            .execute(
                "canvas.create_node",
                &mut ctx,
                &json!({"x": 1.0, "y": 2.0, "text": "n"}),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        let id = value["id"].as_str().unwrap().to_string();
        let kind = KindId::from_u128(1);
        (id, kind)
    }

    fn custom_events(engine: &CommandEngine) -> Vec<Event> {
        engine
            .document()
            .event_log()
            .entries()
            .iter()
            .filter(|event| matches!(event.payload, ResolvedCommand::Custom { .. }))
            .cloned()
            .collect()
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
        let (mut engine, actor) = engine();
        let (id, kind) = create_node(&mut engine, actor);
        let tool = PluginTool::new(descriptor(Some(kind), "write"));
        let mut ctx = ToolContext::new(&mut engine, actor);

        let output = tool
            .execute(&mut ctx, &json!({"id": id, "payload": {"name": "new"}}))
            .unwrap();

        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            json!({"ok": true, "plugin": "outline", "operation": "rename"})
        );
        let events = custom_events(&engine);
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
        let (mut engine, actor) = engine();
        let kind = KindId::from_u128(7);
        let tool = PluginTool::new(descriptor(None, "network"));
        let mut ctx = ToolContext::new(&mut engine, actor);

        tool.execute(
            &mut ctx,
            &json!({"kind": kind.to_string(), "payload": {"q": 1}}),
        )
        .unwrap();

        let events = custom_events(&engine);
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
        let (mut engine, actor) = engine();
        let kind = KindId::from_u128(7);
        let tool = PluginTool::new(descriptor(None, "read"));
        let mut ctx = ToolContext::new(&mut engine, actor);

        tool.execute(&mut ctx, &json!({"kind": kind.to_string()}))
            .unwrap();

        let events = custom_events(&engine);
        match &events[0].payload {
            ResolvedCommand::Custom { payload, .. } => assert_eq!(*payload, Value::Null),
            _ => unreachable!(),
        }
    }

    #[test]
    fn validates_arguments_at_boundary() {
        let (mut engine, actor) = engine();
        let tool = PluginTool::new(descriptor(None, "write"));
        let mut ctx = ToolContext::new(&mut engine, actor);

        assert!(matches!(
            tool.execute(&mut ctx, &json!({"id": "not-a-uuid"})),
            Err(AgentError::InvalidArguments(_))
        ));
        assert!(matches!(
            tool.execute(&mut ctx, &json!({})),
            Err(AgentError::InvalidArguments(_))
        ));
        assert!(matches!(
            tool.execute(&mut ctx, &json!({"kind": 5})),
            Err(AgentError::InvalidArguments(_))
        ));
    }

    #[test]
    fn register_plugin_tools_uses_descriptor_ids() {
        let mut registry = ToolRegistry::new();
        register_plugin_tools(&mut registry, vec![descriptor(None, "read")]);
        assert!(registry.contains("plugin.outline.rename"));
        assert_eq!(
            registry.risk("plugin.outline.rename"),
            Some(ToolRisk::ReadOnly)
        );
    }
}
