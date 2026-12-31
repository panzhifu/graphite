//! Core agent runtime inspired by DeepSeek Harness.

mod anthropic;
mod backend;
mod cancel;
mod chat_wire;
mod collaboration;
mod context;
mod context_policy;
mod deepseek;
mod error;
mod google;
mod interjection;
mod knowledge;
mod loop_engine;
mod mcp;
mod model_info;
mod openai_compatible;
mod openai_responses;
mod permission;
mod provider;
mod session;
mod store;
mod streaming;
mod subagent;
mod token_meter;
mod tool;
mod vision;

pub use anthropic::{AnthropicConfig, AnthropicMessagesAdapter};
pub use backend::{
    AgentBackend, AgentBackendKind, AgentBackendSettings, BackendChildHandle, BackendEvent,
    BackendFormField, BackendFormOrigin, BackendFormRequest, BackendFormResponse,
    BackendInteraction, BackendMcpServer, BackendProcessSpawner, BackendSandboxMode,
    BackendSpawnedProcess, BackendTurnRequest, CommandWrapper, backend_for, run_external_turn,
};
pub use cancel::CancellationToken;
pub use collaboration::{
    AgentInfo, AgentMessage, AgentMessageKind, AgentStatus, Collaboration, CollaborationEvent,
    CollaborationTool, ScopeId,
};

pub use context::{ContextBudget, compress_session};
pub use context_policy::{ContextPolicy, ContextSpec, resolve_context_spec};
pub use deepseek::{DeepSeekAdapter, DeepSeekConfig};
pub use error::{AgentError, AgentResult};
pub use google::{GoogleGenerativeAiAdapter, GoogleGenerativeAiConfig};
pub use interjection::{Interjection, InterjectionBuffer, InterjectionId};
pub use knowledge::{
    Knowledge, KnowledgeAction, KnowledgeArchive, KnowledgeAudit, KnowledgeBudget,
    KnowledgeFileStore, KnowledgeHit, KnowledgeItem, KnowledgeKey, KnowledgeKind,
    KnowledgeMetadata, KnowledgeOutcome, KnowledgeQuery, KnowledgeStore, combine_lexical_semantic,
};
pub use loop_engine::{
    AgentLoop, Message, MockModelAdapter, ModelAction, ModelAdapter, ModelRequest, ModelResponse,
    PeerMessageInput, RemoteCompaction, RemoteCompactionKind, RemoteCompactionResponse, StopReason,
    TokenUsage, TurnBudget, TurnEndReason, format_interjection,
};
pub use mcp::{
    McpClient, McpConfig, McpRemoteTool, McpServerConfig, McpToolBridge, McpToolDispatcher,
    public_tool_name,
};
pub use model_info::{
    DEFAULT_CONTEXT_WINDOW, MIN_CONTEXT_WINDOW, ModelContextInfo, STANDARD_REASONING_LEVELS,
    cached_model_context_info, reasoning_effort_choices, resolve_model_context_info,
    resolve_model_context_window, resolve_reasoning_effort,
};
pub use openai_compatible::{OpenAiCompatibleAdapter, OpenAiCompatibleConfig};
pub use openai_responses::{OpenAiResponsesAdapter, OpenAiResponsesConfig};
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
pub use token_meter::{
    ContextBreakdown, ContextSnapshot, context_snapshot, context_snapshot_with_spec,
};
pub use tool::{NoTools, ToolDispatcher, ToolInvocation, ToolPreflight};
pub use vision::ModelImage;
