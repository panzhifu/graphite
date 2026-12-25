//! Tools are agent-facing intents that read a document snapshot and write
//! through [`CanvasPort`], never touching `&mut Document` directly.

use std::collections::HashMap;

use pg_agent_core::{AgentError, AgentResult};
use pg_model::{ActorId, NodeId, ReadSet, ResolvedCommand, TransactionId};
use pg_tool_api::{ToolCatalog, ToolRisk, ToolSpec};
use serde_json::Value;

use super::port::CanvasPort;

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

    pub fn text_attribute(&self, kind: pg_model::KindId) -> Option<&'static str> {
        self.port.text_attribute(kind)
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
    pub fn undo_last(&mut self) -> Result<(), super::port::PortError> {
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
    ) -> Result<(), super::port::PortError> {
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
    ) -> Result<(), super::port::PortError> {
        self.submit_all(vec![(payload, reads)])
    }
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String>;
}

#[derive(Default)]
pub struct ToolRegistry {
    catalog: ToolCatalog,
    tools: HashMap<String, Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<T: Tool + 'static>(&mut self, tool: T) {
        let spec = tool.spec();
        self.catalog.upsert(spec.clone());
        self.tools.insert(spec.name, Box::new(tool));
    }

    /// Register only when the stable tool name is unused. Returns whether the
    /// tool was inserted; callers use this to reject duplicate plugin bindings.
    pub fn register_unique<T: Tool + 'static>(&mut self, tool: T) -> bool {
        let spec = tool.spec();
        if !self.catalog.insert(spec.clone()) {
            return false;
        }
        self.tools.insert(spec.name, Box::new(tool));
        true
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.catalog.specs()
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.catalog.risk(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.catalog.contains(name)
    }

    #[cfg(test)]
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
    use super::super::port::register_agent_principal;
    use super::*;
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
    fn unique_registration_rejects_duplicate_names() {
        struct Echo;
        impl Tool for Echo {
            fn spec(&self) -> ToolSpec {
                ToolSpec {
                    name: "echo".into(),
                    description: "echo".into(),
                    parameters: json!({}),
                    risk: ToolRisk::ReadOnly,
                }
            }
            fn execute(&self, _ctx: &mut ToolContext<'_>, _args: &Value) -> AgentResult<String> {
                Ok(String::new())
            }
        }

        let mut registry = ToolRegistry::new();
        assert!(registry.register_unique(Echo));
        assert!(!registry.register_unique(Echo));
        assert!(registry.contains("echo"));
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
}
