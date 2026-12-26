//! Canvas tool package: canvas tools and plugins registered into the unified
//! `pg-tool-runtime` registry, plus the narrow `CanvasPort` host interface.

mod canvas_tools;
mod context;
mod movement;
mod plugin_tools;
mod port;
mod text;
mod toolkit;

pub use canvas_tools::preview_connect_nodes_arguments;
pub use context::{CallSource, Caller, CanvasContext};
pub use movement::{MoveApproval, MoveFailure, MoveGuard, move_request};
pub use pg_tool_api::{OperationError, OperationStatus, Receipt};
pub use plugin_tools::PluginTool;
pub use port::{CanvasPort, PortError};
pub use text::CanvasText;
pub use toolkit::CanvasToolkit;

use pg_agent_core::{AgentError, AgentResult, ToolDispatcher, ToolInvocation, ToolRisk, ToolSpec};
use pg_model::{ActorId, AgentToolDescriptor, Document, KindId, Revision, Transaction};
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub fn canvas_tool_registry(
    default_kind: KindId,
    plugins: Vec<AgentToolDescriptor>,
) -> CanvasToolkit {
    let mut toolkit = CanvasToolkit::new();
    canvas_tools::register_canvas_tools(&mut toolkit, default_kind);
    toolkit.register_plugins(plugins);
    toolkit
}

pub struct ReadOnlySnapshot(Arc<Document>);
impl CanvasPort for ReadOnlySnapshot {
    fn document(&self) -> &Document {
        &self.0
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
    fn into_any(self: Box<Self>) -> Option<Box<dyn std::any::Any>> {
        Some(self)
    }
    fn next_revision(&mut self, actor: ActorId) -> Revision {
        Revision::new(self.0.lamport(), actor)
    }
    fn submit(&mut self, _: Transaction) -> Result<(), PortError> {
        Err(PortError::Closed)
    }
    fn undo_last(&mut self) -> Result<(), PortError> {
        Err(PortError::Closed)
    }
}

pub struct HostTools {
    tools: Arc<CanvasToolkit>,
    port: Mutex<CanvasContext>,
    caller: Caller,
    registered: bool,
}

impl HostTools {
    pub fn read_only(
        tools: impl Into<Arc<CanvasToolkit>>,
        snapshot: impl Into<Arc<Document>>,
        actor: ActorId,
    ) -> Self {
        let port = CanvasContext::new(ReadOnlySnapshot(snapshot.into()), actor, CallSource::Child);
        Self::from_context(tools, port, CallSource::Child)
    }

    pub fn new(
        tools: impl Into<Arc<CanvasToolkit>>,
        port: impl CanvasPort + 'static,
        actor: ActorId,
    ) -> Self {
        let port = CanvasContext::new(port, actor, CallSource::Agent);
        Self::from_context(tools, port, CallSource::Agent)
    }

    fn from_context(
        tools: impl Into<Arc<CanvasToolkit>>,
        port: CanvasContext,
        source: CallSource,
    ) -> Self {
        let caller = Caller {
            actor: port.actor(),
            document_id: port.document().id,
            source,
        };
        let registered = port.document().id == caller.document_id
            && port
                .document()
                .principals()
                .contains_key(&caller.actor.get().as_u128());
        Self {
            tools: tools.into(),
            port: Mutex::new(port),
            caller,
            registered,
        }
    }

    fn registered(&self) -> bool {
        self.registered
    }

    fn dispatch(
        &self,
        name: &str,
        arguments: &Value,
        call: Option<&ToolInvocation<'_>>,
    ) -> AgentResult<String> {
        if !self.registered() {
            return Err(unavailable());
        }
        let mut ctx = self.port.lock().map_err(|_| failed())?;
        self.tools
            .dispatch_ctx(self.caller, name, &mut ctx, arguments, call)
    }
}

impl ToolDispatcher for HostTools {
    fn specs(&self) -> Vec<ToolSpec> {
        if !self.registered() {
            return Vec::new();
        }
        self.tools.discover(self.caller)
    }
    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.specs()
            .into_iter()
            .find(|s| s.name == name)
            .map(|s| s.risk)
    }
    fn allows(&self, name: &str, arguments: &Value) -> bool {
        self.registered() && self.tools.allows(self.caller, name, arguments)
    }
    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        self.dispatch(name, arguments, None)
    }
    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        if call.agent.is_some_and(|path| path != "lead") && self.caller.source != CallSource::Child
        {
            return Err(unavailable());
        }
        self.dispatch(call.name, call.arguments, Some(call))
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
