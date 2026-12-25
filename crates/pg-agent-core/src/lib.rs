//! Core agent runtime inspired by DeepSeek Harness.

mod cancel;
mod context;
mod deepseek;
mod error;
mod loop_engine;
mod openai_compatible;
mod permission;
mod provider;
mod session;
mod store;
mod streaming;
mod subagent;
mod tool;

pub use cancel::CancellationToken;

pub use context::{ContextBudget, compress_session};
pub use deepseek::{DeepSeekAdapter, DeepSeekConfig};
pub use error::{AgentError, AgentResult};
pub use loop_engine::{
    AgentLoop, Message, MockModelAdapter, ModelAction, ModelAdapter, ModelRequest, ModelResponse,
    TokenUsage, TurnEndReason,
};
pub use openai_compatible::{OpenAiCompatibleAdapter, OpenAiCompatibleConfig};
pub use permission::{
    AllowAllApproval, ApprovalResolver, DenyAllApproval, PermissionDecision, PermissionMode,
    PermissionPolicy, ToolRisk,
};
pub use pg_tool_api::ToolSpec;
pub use provider::ModelProviderConfig;
pub use session::{
    AGENT_SESSION_VERSION, Session, SessionEvent, SessionId, SessionRecord, SessionSeq, ToolCallId,
};
pub use store::SessionStore;
pub use streaming::{AgentStreamEvent, ModelStreamEvent, ToolCallDelta};
pub use subagent::{
    LocalSubAgentSpawner, SubAgentKind, SubAgentRequest, SubAgentResult, SubAgentSpawner,
};
pub use tool::ToolDispatcher;
