mod canvas_tools;
mod movement;
mod plugin_tools;
mod port;
mod registry;
mod text;
mod tool;

pub use canvas_tools::preview_connect_nodes_arguments;
pub use movement::{MoveApproval, MoveFailure, MoveGuard, move_request};
pub use pg_tool_api::{OperationError, OperationStatus, Receipt};
pub use plugin_tools::{PluginTool, register_plugin_tools};
pub use port::{CanvasPort, PortError};
pub use registry::{CallSource, Caller, ToolRegistry};
pub use text::CanvasText;
pub use tool::{Tool, ToolContext};

use pg_agent_core::{AgentError, AgentResult, ToolDispatcher, ToolInvocation, ToolRisk, ToolSpec};
use pg_model::{ActorId, AgentToolDescriptor, Document, KindId, MOVE_NODE, Revision, Transaction};
use registry::{failed, unavailable};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub fn canvas_tool_registry(
    default_kind: KindId,
    plugins: Vec<AgentToolDescriptor>,
) -> ToolRegistry {
    let mut tools = ToolRegistry::new();
    canvas_tools::register_canvas_tools(&mut tools, default_kind);
    register_plugin_tools(&mut tools, plugins);
    tools
}

pub struct ReadOnlySnapshot(Arc<Document>);
impl CanvasPort for ReadOnlySnapshot {
    fn document(&self) -> &Document {
        &self.0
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

pub struct HostTools<P> {
    tools: Arc<ToolRegistry>,
    port: Mutex<P>,
    caller: Caller,
}
impl HostTools<ReadOnlySnapshot> {
    pub fn read_only(
        tools: impl Into<Arc<ToolRegistry>>,
        snapshot: impl Into<Arc<Document>>,
        actor: ActorId,
    ) -> Self {
        let mut host = Self::new(tools, ReadOnlySnapshot(snapshot.into()), actor);
        host.caller.source = CallSource::Child;
        host
    }
}
impl<P: CanvasPort> HostTools<P> {
    pub fn new(tools: impl Into<Arc<ToolRegistry>>, port: P, actor: ActorId) -> Self {
        let caller = Caller {
            actor,
            document_id: port.document().id,
            source: CallSource::Agent,
        };
        Self {
            tools: tools.into(),
            port: Mutex::new(port),
            caller,
        }
    }
    fn registered(&self) -> bool {
        self.port.lock().is_ok_and(|p| {
            p.document().id == self.caller.document_id
                && p.document()
                    .principals()
                    .contains_key(&self.caller.actor.get().as_u128())
        })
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
        self.tools
            .dispatch(self.caller, name, arguments, call, |tool| {
                let mut port = self.port.lock().map_err(|_| failed())?;
                let mut ctx = ToolContext::new(&mut *port, self.caller.actor);
                self.tools
                    .execute_tool(self.caller, tool, name, &mut ctx, arguments)
            })
    }
    fn execute_move(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        let (id, request) = movement::agent_move(call).map_err(|_| failed())?;
        let approval = MoveApproval {
            caller: self.caller,
            id: &id,
            request: &request,
            cancellation: call.cancellation,
        };
        let status = self.tools.invoke_move(
            || self.port.lock().map_err(|_| OperationError::Unavailable),
            approval,
            call.arguments,
        );
        let output = match status {
            Ok(OperationStatus::Committed(Some(receipt))) => {
                json!({"moved":request.node_id,"x":request.target.x.to_f64(),"y":request.target.y.to_f64(),"version":receipt.version,"change_id":receipt.change_id})
            }
            Ok(OperationStatus::Committed(None)) => json!({"unchanged":request.node_id}),
            Ok(OperationStatus::InProgress) => json!({"status":"in_progress"}),
            Ok(OperationStatus::Unknown { .. }) => {
                return Err(AgentError::ToolFailed {
                    name: MOVE_NODE.into(),
                    message: "commit unknown; verify before retry".into(),
                });
            }
            Ok(OperationStatus::NotCommitted) => return Err(failed()),
            Err(OperationError::Cancelled) => return Err(AgentError::Cancelled),
            Err(OperationError::Denied) => return Err(unavailable()),
            Err(error) => {
                return Err(AgentError::ToolFailed {
                    name: MOVE_NODE.into(),
                    message: error.to_string(),
                });
            }
        };
        Ok(output.to_string())
    }
}
impl<P: CanvasPort> ToolDispatcher for HostTools<P> {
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
        if call.name == MOVE_NODE {
            return self.execute_move(call);
        }
        self.dispatch(call.name, call.arguments, Some(call))
    }
}
