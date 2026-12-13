//! Core agent runtime inspired by DeepSeek Harness.

mod canvas_tools;
mod deepseek;
mod error;
mod loop_engine;
mod permission;
mod port;
mod session;
mod store;
mod streaming;
mod subagent;
mod tool;

pub use canvas_tools::{
    ConnectNodesTool, CreateNodeTool, DeleteNodeTool, EditTextTool, MoveNodeTool, QueryGraphTool,
    canvas_tool_registry, register_canvas_tools,
};
pub use deepseek::{DeepSeekAdapter, DeepSeekConfig};
pub use error::{AgentError, AgentResult};
pub use loop_engine::{
    AgentLoop, Message, MockModelAdapter, ModelAction, ModelAdapter, ModelRequest, ModelResponse,
    TokenUsage, TurnEndReason,
};
pub use permission::{
    AllowAllApproval, ApprovalResolver, DenyAllApproval, PermissionDecision, PermissionMode,
    PermissionPolicy, ToolRisk,
};
pub use port::{CanvasPort, PortError, register_agent_principal};
pub use session::{
    AGENT_SESSION_VERSION, Session, SessionEvent, SessionId, SessionRecord, SessionSeq, ToolCallId,
};
pub use store::SessionStore;
pub use streaming::{AgentStreamEvent, ModelStreamEvent, ToolCallDelta};
pub use subagent::{
    LocalSubAgentSpawner, SubAgentKind, SubAgentRequest, SubAgentResult, SubAgentSpawner,
};
pub use tool::{Tool, ToolContext, ToolRegistry, ToolResult, ToolSpec};
