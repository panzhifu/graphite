//! Tool definitions and call metadata.

use pg_agent_core::{AgentResult, CancellationToken, ToolSpec};
use pg_tool_api::{ToolCapability, ToolContent, ToolOutputSpec};
use serde_json::Value;

/// Per-call identity and cancellation passed to every tool body.
pub struct ToolCall<'a> {
    pub session_id: &'a str,
    pub call_id: &'a str,
    pub cancellation: &'a CancellationToken,
}

impl<'a> ToolCall<'a> {
    pub fn new(session_id: &'a str, call_id: &'a str, cancellation: &'a CancellationToken) -> Self {
        Self {
            session_id,
            call_id,
            cancellation,
        }
    }
}

/// A native tool implementation bound to a host context type.
pub trait Tool<C>: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// Capability required to see and invoke this tool. Defaults to the tool
    /// name when omitted; the permission layer may override this per host.
    fn capability(&self) -> Option<ToolCapability> {
        None
    }

    /// Declared canonical output contract. Defaults to a JSON string.
    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec::default()
    }

    fn execute(&self, ctx: &mut C, call: &ToolCall<'_>, arguments: &Value) -> AgentResult<String>;

    /// Project a successful canonical output into model-facing content blocks.
    fn render(&self, _arguments: &Value, output: &str) -> Vec<ToolContent> {
        vec![ToolContent::text(output)]
    }
}

/// Opaque handle returned when a tool is registered. Disposing it only removes
/// the exact generation that was registered; a replacement with the same name
/// is left untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub(crate) name: String,
    pub(crate) generation: u64,
    pub(crate) scope: Option<String>,
}

impl Registration {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    EmptyName,
    DuplicateName,
}
