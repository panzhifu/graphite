mod canvas_tools;
mod plugin_tools;
mod port;
mod tool;

pub use canvas_tools::preview_connect_nodes_arguments;
use pg_agent_core::{AgentResult, ToolSpec};
use pg_model::{ActorId, AgentToolDescriptor, KindId};
pub use plugin_tools::{PluginTool, register_plugin_tools};
pub use port::{CanvasPort, PortError};
use serde_json::Value;
use std::sync::Mutex;
pub use tool::{Tool, ToolContext, ToolRegistry};

pub fn canvas_tool_registry(
    default_kind: KindId,
    plugins: Vec<AgentToolDescriptor>,
) -> ToolRegistry {
    let mut tools = ToolRegistry::new();
    canvas_tools::register_canvas_tools(&mut tools, default_kind);
    register_plugin_tools(&mut tools, plugins);
    tools
}

pub struct HostTools<P> {
    tools: ToolRegistry,
    port: Mutex<P>,
    actor: ActorId,
}

impl<P: CanvasPort> HostTools<P> {
    pub fn new(tools: ToolRegistry, port: P, actor: ActorId) -> Self {
        Self {
            tools,
            port: Mutex::new(port),
            actor,
        }
    }
}

impl<P: CanvasPort> pg_agent_core::ToolDispatcher for HostTools<P> {
    fn specs(&self) -> Vec<ToolSpec> {
        self.tools.specs()
    }

    fn risk(&self, name: &str) -> Option<pg_agent_core::ToolRisk> {
        self.tools.risk(name)
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        let mut port = self.port.lock().map_err(|_| PortError::Closed)?;
        let mut ctx = ToolContext::new(&mut *port, self.actor);
        self.tools.execute(name, &mut ctx, arguments)
    }
}
