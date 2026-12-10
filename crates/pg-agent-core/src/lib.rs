//! Core agent runtime inspired by DeepSeek Harness.

mod deepseek;
mod error;
mod loop_engine;
mod permission;
mod session;
mod store;
mod streaming;
mod subagent;
mod tool;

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
pub use session::{
    AGENT_SESSION_VERSION, Session, SessionEvent, SessionId, SessionRecord, SessionSeq, ToolCallId,
};
pub use store::SessionStore;
pub use streaming::{AgentStreamEvent, ModelStreamEvent, ToolCallDelta};
pub use subagent::{
    LocalSubAgentSpawner, SubAgentKind, SubAgentRequest, SubAgentResult, SubAgentSpawner,
};
pub use tool::{Tool, ToolRegistry, ToolResult, ToolSpec};
