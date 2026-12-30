//! Tool dispatch boundary consumed by the Agent loop.
//!
//! The loop only needs descriptors, risk metadata and an execution result. The
//! host owns the concrete tool trait, registry, canvas port and parameter
//! conversion.

pub use pg_tool_api::ToolSpec;
use pg_tool_api::{ToolProgress, ToolRisk};
use serde_json::Value;

use crate::{
    AgentError, AgentResult, CancellationToken, SessionId, ToolCallId, collaboration::Member,
};

pub struct ToolInvocation<'a> {
    pub name: &'a str,
    pub arguments: &'a Value,
    pub agent: Option<&'a str>,
    pub session_id: &'a SessionId,
    pub call_id: &'a ToolCallId,
    pub cancellation: &'a CancellationToken,
    pub progress: Option<&'a dyn Fn(ToolProgress)>,
    pub(crate) member: Option<&'a Member>,
}

/// Optional host preflight decision before risk approval and execution.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolPreflight {
    Allow,
    AllowWithContext(String),
    Deny(String),
    Ask(String),
    Updated {
        arguments: Value,
        context: Option<String>,
    },
}

pub trait ToolDispatcher: Send + Sync {
    fn specs(&self) -> Vec<ToolSpec>;

    fn risk(&self, name: &str) -> Option<ToolRisk>;

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String>;

    /// Additional target and argument restrictions, including on delegated calls.
    /// Hosts must still check live access at execution time.
    fn allows(&self, name: &str, _arguments: &Value) -> bool {
        self.risk(name).is_some()
    }

    fn preflight(&self, _call: &ToolInvocation<'_>) -> ToolPreflight {
        ToolPreflight::Allow
    }

    fn postflight(
        &self,
        _call: &ToolInvocation<'_>,
        output: AgentResult<String>,
    ) -> AgentResult<String> {
        output
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        self.execute(call.name, call.arguments)
    }

    /// Optional explanation when `name` exists for the host but is not
    /// currently available to the model (for example a deferred tool that was
    /// not loaded yet). Used instead of the generic permission denial text.
    fn unavailable_reason(&self, _name: &str) -> Option<String> {
        None
    }

    /// Deferred tools activated during the last dispatcher call (for example by
    /// `tool_search`), so the loop can record session-scoped load events.
    fn drain_loaded_tools(&self) -> Vec<String> {
        Vec::new()
    }
}

pub struct NoTools;
impl ToolDispatcher for NoTools {
    fn specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }
    fn risk(&self, _: &str) -> Option<ToolRisk> {
        None
    }
    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        Err(AgentError::UnknownTool(name.into()))
    }
}
