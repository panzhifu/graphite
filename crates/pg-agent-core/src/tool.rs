//! Tools are agent-facing intents that read a document snapshot and write
//! through [`CanvasPort`], never touching `&mut Document` directly.

use std::collections::HashMap;

use pg_model::{ActorId, NodeId, ReadSet, ResolvedCommand, TransactionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::{AgentError, AgentResult},
    permission::ToolRisk,
    port::CanvasPort,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default)]
    pub risk: ToolRisk,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub call_id: crate::session::ToolCallId,
    pub name: String,
    pub output: String,
    pub ok: bool,
}

/// Per-call kernel access handed to a tool.
pub struct ToolContext<'a> {
    port: &'a mut dyn CanvasPort,
    actor: ActorId,
    seq: u64,
}

impl<'a> ToolContext<'a> {
    pub fn new(port: &'a mut dyn CanvasPort, actor: ActorId) -> Self {
        let revision = port.next_revision(actor);
        Self {
            port,
            actor,
            seq: revision.lamport() + 1,
        }
    }

    pub fn actor(&self) -> ActorId {
        self.actor
    }

    pub fn document(&self) -> &pg_model::Document {
        self.port.document()
    }

    /// Next revision, unique per actor via the document's lamport clock.
    pub fn next_revision(&mut self) -> pg_model::Revision {
        let revision = pg_model::Revision::new(self.seq, self.actor);
        self.seq = self.seq.saturating_add(1);
        revision
    }

    /// Reserve `count` consecutive revision numbers, returning the first.
    /// CRDT text insertions consume one number per character.
    pub fn reserve(&mut self, count: u64) -> pg_model::Revision {
        let revision = self.next_revision();
        self.seq = self.seq.saturating_add(count.saturating_sub(1));
        revision
    }

    pub fn node_read(&self, id: NodeId) -> ReadSet {
        ReadSet::Node {
            id,
            version: self.document().version_of(id),
        }
    }

    /// Replay the most recent transaction's inverse via the host history.
    pub fn undo_last(&mut self) -> Result<(), crate::port::PortError> {
        self.port.undo_last()
    }

    fn command_in(
        &mut self,
        transaction: TransactionId,
        payload: ResolvedCommand,
        reads: Vec<ReadSet>,
    ) -> pg_model::Command {
        pg_model::Command::new(
            pg_model::EventId::new(),
            transaction,
            self.actor,
            self.next_revision(),
            reads,
            payload,
        )
    }

    /// Submit several payloads as one transaction (one undo unit).
    pub fn submit_all(
        &mut self,
        drafts: Vec<(ResolvedCommand, Vec<ReadSet>)>,
    ) -> Result<(), crate::port::PortError> {
        if drafts.is_empty() {
            return Ok(());
        }
        let transaction = TransactionId::new();
        let commands = drafts
            .into_iter()
            .map(|(payload, reads)| self.command_in(transaction, payload, reads))
            .collect();
        self.port.submit(pg_model::Transaction::new(
            transaction,
            self.actor,
            commands,
        ))
    }

    pub fn submit_payload(
        &mut self,
        payload: ResolvedCommand,
        reads: Vec<ReadSet>,
    ) -> Result<(), crate::port::PortError> {
        self.submit_all(vec![(payload, reads)])
    }
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String>;
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<T: Tool + 'static>(&mut self, tool: T) {
        let spec = tool.spec();
        self.tools.insert(spec.name.clone(), Box::new(tool));
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.values().map(|tool| tool.spec()).collect()
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.tools.get(name).map(|tool| tool.spec().risk)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.get(name).map(|tool| tool.as_ref())
    }

    pub fn execute(
        &self,
        name: &str,
        ctx: &mut ToolContext<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| AgentError::UnknownTool(name.to_string()))?;
        tool.execute(ctx, arguments)
            .map_err(|error| AgentError::ToolFailed {
                name: name.to_string(),
                message: error.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{canvas_tool_registry, port::register_agent_principal};
    use pg_model::{CommandEngine, Document, DocumentId};
    use serde_json::json;

    fn engine() -> (CommandEngine, ActorId) {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        register_agent_principal(&mut document, actor);
        (CommandEngine::new(document), actor)
    }

    #[test]
    fn registry_executes_tool() {
        struct Echo;
        impl Tool for Echo {
            fn spec(&self) -> ToolSpec {
                ToolSpec {
                    name: "echo".into(),
                    description: "echo".into(),
                    parameters: json!({"type": "object"}),
                    risk: ToolRisk::ReadOnly,
                }
            }
            fn execute(&self, _ctx: &mut ToolContext<'_>, args: &Value) -> AgentResult<String> {
                Ok(args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into())
            }
        }

        let (mut engine, actor) = engine();
        let mut registry = ToolRegistry::new();
        registry.register(Echo);
        let mut ctx = ToolContext::new(&mut engine, actor);
        assert_eq!(
            registry
                .execute("echo", &mut ctx, &json!({"text": "hi"}))
                .unwrap(),
            "hi"
        );
    }

    #[test]
    fn registry_reports_unknown_tool() {
        let (mut engine, actor) = engine();
        let registry = ToolRegistry::new();
        let mut ctx = ToolContext::new(&mut engine, actor);
        assert!(matches!(
            registry.execute("missing", &mut ctx, &json!({})),
            Err(AgentError::UnknownTool(_))
        ));
    }

    #[test]
    fn canvas_tools_round_trip() {
        let registry = canvas_tool_registry();
        let (mut engine, actor) = engine();
        let mut ctx = ToolContext::new(&mut engine, actor);
        let out = registry
            .execute(
                "canvas.create_node",
                &mut ctx,
                &json!({"x": 1.0, "y": 2.0, "text": "hello"}),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&out).unwrap();
        let id = value["id"].as_str().unwrap();

        let mut ctx = ToolContext::new(&mut engine, actor);
        let query = registry
            .execute("canvas.query_graph", &mut ctx, &json!({}))
            .unwrap();
        let query: Value = serde_json::from_str(&query).unwrap();
        assert_eq!(query["nodes"][0]["id"], id);
        assert_eq!(query["nodes"][0]["text"], "hello");
    }
}
