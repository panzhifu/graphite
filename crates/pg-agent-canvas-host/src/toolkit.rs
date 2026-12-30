//! Canvas tool package: owns the unified runtime registry plus canvas-specific
//! host services (authorizer callback, text projection, plugins, move approval
//! and operation journal). It is not a second registry.

use crate::context::{CallSource, Caller, CanvasContext};
use crate::movement::{MoveApproval, MoveNodeTool, move_request};
use crate::plugin_tools::register_plugin_tools;
use crate::{CanvasText, failed, unavailable};
use pg_agent_core::{
    AgentError, AgentResult, CancellationToken, CollaborationTool, ToolRisk, ToolSpec,
};
use pg_model::{ActorId, AgentToolDescriptor, MOVE_NODE};
use pg_tool_api::{OperationError, ToolCapability};
use pg_tool_runtime::{
    OperationJournal, RegisterError, Registration, Tool, ToolCall, ToolRegistry,
};
use serde_json::Value;
use std::{
    hash::{Hash, Hasher},
    sync::{Arc, Mutex},
    time::Instant,
};

pub(crate) type Access = dyn Fn(&Caller, &ToolSpec, Option<&Value>) -> bool + Send + Sync;
type Approval = dyn Fn(&MoveApproval<'_>) -> Option<Instant> + Send + Sync;
type PluginAccess = dyn Fn(&AgentToolDescriptor) -> bool + Send + Sync;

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

pub(crate) struct CanvasServices {
    pub(crate) authorize: Mutex<Arc<Access>>,
    pub(crate) approval: Mutex<Arc<Approval>>,
    pub(crate) plugin_enabled: Mutex<Arc<PluginAccess>>,
    pub(crate) text: Mutex<Option<Arc<dyn CanvasText>>>,
    pub(crate) plugins: Mutex<Vec<AgentToolDescriptor>>,
    pub(crate) journal: OperationJournal<Identity>,
}

impl Default for CanvasServices {
    fn default() -> Self {
        Self {
            authorize: Mutex::new(Arc::new(|_, _, _| false)),
            approval: Mutex::new(Arc::new(|_| None)),
            plugin_enabled: Mutex::new(Arc::new(|_| false)),
            text: Mutex::new(None),
            plugins: Mutex::new(Vec::new()),
            journal: OperationJournal::new(),
        }
    }
}

impl CanvasServices {
    pub(crate) fn raw_authorize(
        &self,
        caller: &Caller,
        spec: &ToolSpec,
        args: Option<&Value>,
    ) -> bool {
        self.authorize
            .lock()
            .is_ok_and(|check| (check)(caller, spec, args))
    }

    pub(crate) fn authorize_runtime(
        &self,
        caller: &Caller,
        spec: &ToolSpec,
        args: Option<&Value>,
    ) -> bool {
        (caller.source != CallSource::Child || spec.risk == ToolRisk::ReadOnly)
            && self.raw_authorize(caller, spec, args)
    }

    pub(crate) fn approval(&self, approval: &MoveApproval<'_>) -> Option<Instant> {
        self.approval.lock().ok().and_then(|f| (f)(approval))
    }

    pub(crate) fn set_approval(
        &self,
        approve: impl Fn(&MoveApproval<'_>) -> Option<Instant> + Send + Sync + 'static,
    ) {
        if let Ok(mut slot) = self.approval.lock() {
            *slot = Arc::new(approve);
        }
    }

    pub(crate) fn plugin_allowed(&self, descriptor: &AgentToolDescriptor) -> bool {
        self.plugin_enabled
            .lock()
            .is_ok_and(|check| (check)(descriptor))
    }

    pub(crate) fn any_plugin_enabled(&self) -> bool {
        self.plugins
            .lock()
            .map(|plugins| plugins.iter().any(|p| self.plugin_allowed(p)))
            .unwrap_or(false)
    }

    pub(crate) fn text(&self) -> Option<Arc<dyn CanvasText>> {
        self.text.lock().ok().and_then(|slot| slot.clone())
    }

    pub(crate) fn has_text(&self) -> bool {
        self.text.lock().is_ok_and(|slot| slot.is_some())
    }

    pub(crate) fn push_plugin(&self, descriptor: &AgentToolDescriptor) {
        if let Ok(mut plugins) = self.plugins.lock() {
            plugins.push(descriptor.clone());
        }
    }
}

pub struct CanvasToolkit {
    pub(crate) runtime: ToolRegistry<CanvasContext, Caller>,
    pub(crate) services: Arc<CanvasServices>,
}

impl Default for CanvasToolkit {
    fn default() -> Self {
        let services = Arc::new(CanvasServices::default());
        let gate = services.clone();
        let runtime = ToolRegistry::new()
            .with_authorizer(move |caller, spec, args| gate.authorize_runtime(caller, spec, args));
        Self { runtime, services }
    }
}

impl CanvasToolkit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_authorizer(
        self,
        check: impl Fn(&Caller, &ToolSpec, Option<&Value>) -> bool + Send + Sync + 'static,
    ) -> Self {
        if let Ok(mut slot) = self.services.authorize.lock() {
            *slot = Arc::new(check);
        }
        self
    }

    pub fn with_plugin_access(
        self,
        enabled: impl Fn(&AgentToolDescriptor) -> bool + Send + Sync + 'static,
    ) -> Self {
        if let Ok(mut slot) = self.services.plugin_enabled.lock() {
            *slot = Arc::new(enabled);
        }
        self
    }

    pub fn with_move_approval(
        self,
        approve: impl Fn(&MoveApproval<'_>) -> Option<Instant> + Send + Sync + 'static,
    ) -> Self {
        self.services.set_approval(approve);
        self
    }

    pub fn with_text_access(self, adapter: impl CanvasText + 'static) -> Self {
        if let Ok(mut slot) = self.services.text.lock() {
            *slot = Some(Arc::new(adapter));
        }
        self
    }

    pub fn with_operation_limit(self, limit: usize) -> Self {
        self.services.journal.set_limit(limit);
        self
    }

    pub fn register<T: Tool<CanvasContext> + 'static>(&mut self, tool: T) {
        self.register_unique(tool);
    }

    pub fn register_move(&mut self) -> bool {
        self.runtime
            .register(MoveNodeTool::new(self.services.clone()))
    }

    pub fn register_unique<T: Tool<CanvasContext> + 'static>(&mut self, tool: T) -> bool {
        if tool.name() == MOVE_NODE {
            return false;
        }
        self.runtime.register(tool)
    }

    pub(crate) fn register_conditional<T: Tool<CanvasContext> + 'static>(
        &mut self,
        tool: T,
        when: impl Fn(&Caller) -> bool + Send + Sync + 'static,
    ) -> Result<Registration, RegisterError> {
        self.runtime.register_conditional(tool, when)
    }

    pub(crate) fn register_plugins(&mut self, descriptors: Vec<AgentToolDescriptor>) {
        register_plugin_tools(self, descriptors);
    }

    pub fn register_collaboration_tools(&mut self) -> usize {
        CollaborationTool::ALL
            .into_iter()
            .filter(|tool| self.runtime.register(CollaborationAdapter(*tool)))
            .count()
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.runtime.specs()
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.runtime.risk(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.runtime.contains(name)
    }

    pub fn discover(&self, caller: Caller) -> Vec<ToolSpec> {
        self.runtime.discover(&caller)
    }

    pub fn allows(&self, caller: Caller, name: &str, args: &Value) -> bool {
        self.runtime.allows(&caller, name, args)
            && (name != MOVE_NODE
                || move_request(pg_model::OperationId::from_u128(0), args)
                    .is_ok_and(|request| request.document_id == caller.document_id))
    }

    pub(crate) fn check_invoke_operation(
        &self,
        caller: Caller,
        ctx: &CanvasContext,
        args: &Value,
    ) -> AgentResult<()> {
        if caller.source == CallSource::Child {
            return Err(unavailable());
        }
        let id = pg_model::NodeId::parse(args["id"].as_str().ok_or_else(unavailable)?)
            .map_err(|_| unavailable())?;
        let kind = ctx.document().nodes().get(id).ok_or_else(unavailable)?.kind;
        let forwarded = serde_json::json!({
            "id": id,
            "payload": args.get("payload").cloned().unwrap_or_else(|| serde_json::json!({}))
        });
        let plugins = self
            .services
            .plugins
            .lock()
            .map_err(|_| unavailable())?
            .clone();
        let mut matches = plugins
            .iter()
            .filter(|p| p.kind == Some(kind) && args["operation"] == p.operation);
        let plugin = matches.next().ok_or_else(unavailable)?;
        if matches.next().is_some()
            || !self.services.plugin_allowed(plugin)
            || !self
                .services
                .raw_authorize(&caller, &plugin_spec(plugin), Some(&forwarded))
        {
            return Err(unavailable());
        }
        Ok(())
    }

    pub fn execute(
        &self,
        name: &str,
        ctx: &mut CanvasContext,
        args: &Value,
    ) -> AgentResult<String> {
        let caller = Caller {
            actor: ctx.actor(),
            document_id: ctx.document().id,
            source: CallSource::Workflow,
        };
        self.dispatch_ctx(caller, name, ctx, args, None)
    }

    pub(crate) fn dispatch_ctx(
        &self,
        caller: Caller,
        name: &str,
        ctx: &mut CanvasContext,
        args: &Value,
        invocation: Option<&pg_agent_core::ToolInvocation<'_>>,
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
            self.check_invoke_operation(caller, ctx, args)?;
        }
        ctx.reset_for_call(caller, self.services.text());
        let token = CancellationToken::default();
        let call = match invocation {
            Some(invocation) => ToolCall::new(
                invocation.session_id.as_str(),
                invocation.call_id.as_str(),
                invocation.cancellation,
            )
            .with_invocation(invocation),
            None => ToolCall::new("", "", &token),
        };
        let result = self.runtime.execute(&caller, name, ctx, &call, args);
        map_host_error(result)
    }

    pub fn move_node(
        &self,
        port: &mut dyn crate::CanvasPort,
        actor: ActorId,
        source: CallSource,
        request: pg_model::MoveNodeRequest,
        cancellation: &CancellationToken,
    ) -> Result<pg_tool_api::OperationStatus, OperationError> {
        let caller = Caller {
            actor,
            source,
            document_id: port.document().id,
        };
        let id = request.operation_id.to_string();
        let arguments = serde_json::json!({
            "document_id": request.document_id,
            "id": request.node_id,
            "expected_version": request.expected_version,
            "x": request.target.x.to_f64(),
            "y": request.target.y.to_f64()
        });
        let operation_kind = MoveApproval {
            caller,
            id: &id,
            request: &request,
            cancellation,
        };
        self.services.invoke_move(port, operation_kind, &arguments)
    }
}

impl CanvasServices {
    pub(crate) fn invoke_move_ctx(
        self: &Arc<Self>,
        ctx: &mut CanvasContext,
        caller: Caller,
        request: &pg_model::MoveNodeRequest,
        arguments: &Value,
        cancellation: &CancellationToken,
        approval_id: &str,
    ) -> Result<pg_tool_api::OperationStatus, OperationError> {
        self.invoke_move(
            ctx.port_mut(),
            MoveApproval {
                caller,
                id: approval_id,
                request,
                cancellation,
            },
            arguments,
        )
    }
}

pub(crate) fn plugin_spec(descriptor: &AgentToolDescriptor) -> ToolSpec {
    ToolSpec {
        name: descriptor.id.clone(),
        description: descriptor.description.clone(),
        parameters: descriptor.parameters.clone(),
        risk: crate::plugin_tools::risk_from_str(&descriptor.risk),
        ..Default::default()
    }
}

pub(crate) fn map_host_error(result: AgentResult<String>) -> AgentResult<String> {
    result.map_err(|error| match error {
        AgentError::Cancelled => AgentError::Cancelled,
        _ => failed(),
    })
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct CollaborationArgs(serde_json::Map<String, Value>);

pub(crate) struct CollaborationAdapter(CollaborationTool);

impl Tool<CanvasContext> for CollaborationAdapter {
    type Args = CollaborationArgs;
    type Output = pg_tool_api::ToolOutput;

    fn name(&self) -> &str {
        match self.0 {
            CollaborationTool::Spawn => "spawn_agent",
            CollaborationTool::List => "list_agents",
            CollaborationTool::Send => "send_message",
            CollaborationTool::Wait => "wait_agent",
            CollaborationTool::Interrupt => "interrupt_agent",
        }
    }

    fn description(&self, _ctx: &pg_tool_runtime::ListToolsContext) -> String {
        self.0.spec().description
    }

    fn schema(&self, _ctx: &pg_tool_runtime::ListToolsContext) -> Value {
        self.0.spec().parameters
    }

    fn risk(&self) -> ToolRisk {
        self.0.spec().risk
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("agent.collaboration").ok()
    }

    fn execute(
        &self,
        _ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: CollaborationArgs,
    ) -> AgentResult<pg_tool_api::ToolOutput> {
        let _ = args.0;
        let invocation = call.invocation.ok_or_else(unavailable)?;
        self.0
            .execute(invocation)
            .map(pg_tool_api::ToolOutput::Text)
    }
}
