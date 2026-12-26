//! Around wrapper hook for timeout, metrics and cross-cutting tool concerns.

use crate::ToolCall;
use pg_agent_core::{AgentResult, ToolSpec};
use serde_json::Value;

/// Wraps the tool body. Implementations receive the already-authorized call
/// and must invoke `next()` at most once for normal execution.
pub trait ToolAround<A>: Send + Sync {
    fn around(
        &self,
        access: &A,
        spec: &ToolSpec,
        arguments: &Value,
        call: &ToolCall<'_>,
        next: &mut dyn FnMut() -> AgentResult<String>,
    ) -> AgentResult<String>;
}

impl<A, F> ToolAround<A> for F
where
    F: for<'b> Fn(
            &A,
            &ToolSpec,
            &Value,
            &ToolCall<'b>,
            &mut dyn FnMut() -> AgentResult<String>,
        ) -> AgentResult<String>
        + Send
        + Sync,
{
    fn around(
        &self,
        access: &A,
        spec: &ToolSpec,
        arguments: &Value,
        call: &ToolCall<'_>,
        next: &mut dyn FnMut() -> AgentResult<String>,
    ) -> AgentResult<String> {
        self(access, spec, arguments, call, next)
    }
}

/// Cooperative timeout/metadata declaration. The runtime checks the deadline
/// after the body returns; long-running tools should also observe
/// `ToolCall::cancellation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolTiming {
    pub timeout: Option<std::time::Duration>,
}
