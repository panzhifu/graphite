use crate::{CanvasText, MoveApproval, Tool, ToolContext};
use pg_agent_core::{AgentError, AgentResult, CollaborationTool, ToolInvocation};
use pg_model::{ActorId, AgentToolDescriptor, DocumentId, MOVE_NODE, NodeId};
use pg_tool_api::{ToolRisk, ToolRuntime, ToolSpec};
use serde_json::{Value, json};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallSource {
    Drag,
    Shortcut,
    Agent,
    Workflow,
    Child,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    pub actor: ActorId,
    pub document_id: DocumentId,
    pub source: CallSource,
}

// Only the authenticated actor scopes the journal. Source affects authorization,
// and a changed document must conflict with the original request fingerprint.
#[derive(Clone, Copy)]
pub(crate) struct Identity(pub Caller);
impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.0.actor == other.0.actor
    }
}
impl Eq for Identity {}
impl Hash for Identity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.actor.hash(state);
    }
}

pub(crate) type Access = dyn Fn(&Caller, &ToolSpec, Option<&Value>) -> bool + Send + Sync;
type Approval = dyn Fn(&MoveApproval<'_>) -> Option<Instant> + Send + Sync;
type PluginAccess = dyn Fn(&AgentToolDescriptor) -> bool + Send + Sync;
pub(crate) enum Binding {
    Tool(Box<dyn Tool>),
    Move,
    Collaboration(CollaborationTool),
}

pub struct ToolRegistry {
    pub(crate) runtime: ToolRuntime<Binding, Identity>,
    pub(crate) authorize: Arc<Access>,
    pub(crate) approval: Box<Approval>,
    plugins: Vec<AgentToolDescriptor>,
    enabled: Box<PluginAccess>,
    text: Option<Arc<dyn CanvasText>>,
}
impl Default for ToolRegistry {
    fn default() -> Self {
        Self {
            runtime: ToolRuntime::new(),
            authorize: Arc::new(|_, _, _| false),
            approval: Box::new(|_| None),
            plugins: Vec::new(),
            enabled: Box::new(|_| false),
            text: None,
        }
    }
}

pub(crate) fn unavailable() -> AgentError {
    AgentError::UnknownTool("unavailable".into())
}
pub(crate) fn failed() -> AgentError {
    AgentError::ToolFailed {
        name: "host".into(),
        message: "request rejected".into(),
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    /// Called for visibility (None) and again for the actual arguments. Deny
    /// unknown names, fields and targets. May run in the commit critical section.
    pub fn with_authorizer(
        mut self,
        check: impl Fn(&Caller, &ToolSpec, Option<&Value>) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.authorize = Arc::new(check);
        let authorize = self.authorize.clone();
        self.runtime = self.runtime.with_authorizer(move |who, spec, args| {
            (who.0.source != CallSource::Child || spec.risk == ToolRisk::ReadOnly)
                && authorize(&who.0, spec, args)
        });
        self
    }
    /// Check the live registration, including its implementation generation.
    pub fn with_plugin_access(
        mut self,
        enabled: impl Fn(&AgentToolDescriptor) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.enabled = Box::new(enabled);
        self
    }
    /// Return the expiry of this exact approval. Local gestures use only the authorizer.
    pub fn with_move_approval(
        mut self,
        approve: impl Fn(&MoveApproval<'_>) -> Option<Instant> + Send + Sync + 'static,
    ) -> Self {
        self.approval = Box::new(approve);
        self
    }
    pub fn with_text_access(mut self, adapter: impl CanvasText + 'static) -> Self {
        self.text = Some(Arc::new(adapter));
        self
    }
    pub fn with_operation_limit(mut self, limit: usize) -> Self {
        self.runtime = self.runtime.with_operation_limit(limit);
        self
    }
    pub fn register<T: Tool + 'static>(&mut self, tool: T) {
        self.register_unique(tool);
    }
    pub fn register_unique<T: Tool + 'static>(&mut self, tool: T) -> bool {
        let spec = tool.spec();
        let plugin = tool.plugin_descriptor().cloned();
        if plugin.as_ref().is_some_and(|p| p.id != spec.name)
            || spec.name == MOVE_NODE
            || !self.runtime.register(spec, Binding::Tool(Box::new(tool)))
        {
            return false;
        }
        if let Some(descriptor) = plugin {
            self.plugins.push(descriptor);
        }
        true
    }
    pub fn register_collaboration_tools(&mut self) -> usize {
        CollaborationTool::ALL
            .into_iter()
            .filter(|tool| {
                self.runtime
                    .register(tool.spec(), Binding::Collaboration(*tool))
            })
            .count()
    }
    /// Registration inspection only. Send discover(caller) to clients.
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.runtime.catalog().specs()
    }
    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.runtime.catalog().risk(name)
    }
    pub fn contains(&self, name: &str) -> bool {
        self.runtime.catalog().contains(name)
    }

    fn available(&self, caller: Caller, name: &str) -> bool {
        if name == "canvas.edit_text" && self.text.is_none() {
            return false;
        }
        if name == "canvas.invoke_node_operation" {
            return caller.source != CallSource::Child
                && self.plugins.iter().any(|p| (self.enabled)(p));
        }
        self.plugins
            .iter()
            .find(|p| p.id == name)
            .is_none_or(|p| caller.source != CallSource::Child && (self.enabled)(p))
    }
    pub fn discover(&self, caller: Caller) -> Vec<ToolSpec> {
        self.runtime
            .discover(&Identity(caller))
            .into_iter()
            .filter(|s| self.available(caller, &s.name))
            .collect()
    }
    pub fn allows(&self, caller: Caller, name: &str, args: &Value) -> bool {
        self.runtime.allows(&Identity(caller), name, args)
            && self.available(caller, name)
            && (name != MOVE_NODE
                || crate::move_request(pg_model::OperationId::from_u128(0), args)
                    .is_ok_and(|request| request.document_id == caller.document_id))
    }
    pub fn execute(
        &self,
        name: &str,
        ctx: &mut ToolContext<'_>,
        args: &Value,
    ) -> AgentResult<String> {
        let caller = Caller {
            actor: ctx.actor(),
            document_id: ctx.document().id,
            source: CallSource::Workflow,
        };
        self.dispatch(caller, name, args, None, |tool| {
            self.execute_tool(caller, tool, name, ctx, args)
        })
    }

    pub(crate) fn dispatch(
        &self,
        caller: Caller,
        name: &str,
        args: &Value,
        call: Option<&ToolInvocation<'_>>,
        execute: impl FnOnce(&dyn Tool) -> AgentResult<String>,
    ) -> AgentResult<String> {
        self.runtime
            .invoke(&Identity(caller), name, args, |binding, _| {
                if !self.available(caller, name) {
                    return Err(unavailable());
                }
                if call.is_some_and(|c| c.cancellation.is_cancelled()) {
                    return Err(AgentError::Cancelled);
                }
                let result = match binding {
                    Binding::Tool(tool) => execute(tool.as_ref()),
                    Binding::Collaboration(tool) => tool.execute(call.ok_or_else(unavailable)?),
                    Binding::Move => return Err(unavailable()),
                };
                result.map_err(|err| match err {
                    AgentError::Cancelled => AgentError::Cancelled,
                    _ => failed(),
                })
            })
            .map_err(|_| unavailable())?
    }

    pub(crate) fn execute_tool(
        &self,
        caller: Caller,
        tool: &dyn Tool,
        name: &str,
        ctx: &mut ToolContext<'_>,
        args: &Value,
    ) -> AgentResult<String> {
        if ctx.document().id != caller.document_id
            || ctx.actor() != caller.actor
            || !ctx
                .document()
                .principals()
                .contains_key(&caller.actor.get().as_u128())
        {
            return Err(failed());
        }
        if name == "canvas.invoke_node_operation" {
            self.check_operation(caller, ctx, args)?;
        }
        ctx.text = self.text.clone();
        let result = tool.execute(ctx, args);
        ctx.text = None;
        result
    }

    fn check_operation(
        &self,
        caller: Caller,
        ctx: &ToolContext<'_>,
        args: &Value,
    ) -> AgentResult<()> {
        let id = NodeId::parse(args["id"].as_str().ok_or_else(unavailable)?)
            .map_err(|_| unavailable())?;
        let kind = ctx.document().nodes().get(id).ok_or_else(unavailable)?.kind;
        let forwarded =
            json!({"id":id,"payload":args.get("payload").cloned().unwrap_or_else(||json!({}))});
        let mut matches = self
            .plugins
            .iter()
            .filter(|p| p.kind == Some(kind) && args["operation"] == p.operation);
        let plugin = matches.next().ok_or_else(unavailable)?;
        if matches.next().is_some() || !self.allows(caller, &plugin.id, &forwarded) {
            return Err(unavailable());
        }
        Ok(())
    }
}
