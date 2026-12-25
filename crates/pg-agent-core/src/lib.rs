//! Core agent runtime inspired by DeepSeek Harness.

mod cancel;
mod chat_wire;
mod collaboration;
mod context;
mod deepseek;
mod error;
mod knowledge;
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
pub use collaboration::{
    AgentInfo, AgentMessage, AgentMessageKind, AgentStatus, Collaboration, CollaborationEvent,
    CollaborationTool, ScopeId,
};

pub use context::{ContextBudget, compress_session};
pub use deepseek::{DeepSeekAdapter, DeepSeekConfig};
pub use error::{AgentError, AgentResult};
pub use knowledge::{
    Knowledge, KnowledgeAction, KnowledgeArchive, KnowledgeBudget, KnowledgeItem, KnowledgeKey,
    KnowledgeKind, KnowledgeStore,
};
pub use loop_engine::{
    AgentLoop, Message, MockModelAdapter, ModelAction, ModelAdapter, ModelRequest, ModelResponse,
    TokenUsage, TurnEndReason,
};
pub use openai_compatible::{OpenAiCompatibleAdapter, OpenAiCompatibleConfig};
pub use permission::{
    AllowAllApproval, ApprovalRequest, ApprovalResolver, DenyAllApproval, PermissionDecision,
    PermissionMode, PermissionPolicy, ToolRisk,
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
pub use tool::{NoTools, ToolDispatcher, ToolInvocation};
