use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentResult, CancellationToken, SessionId, ToolCallId};

pub use pg_tool_api::ToolRisk;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Deny,
    Readonly,
    #[default]
    Default,
    Trust,
    Yolo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Deny,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionPolicy {
    pub mode: PermissionMode,
}

impl PermissionPolicy {
    pub fn new(mode: PermissionMode) -> Self {
        Self { mode }
    }

    pub fn decide(self, risk: ToolRisk) -> PermissionDecision {
        match (self.mode, risk) {
            (PermissionMode::Deny, _) => PermissionDecision::Deny,
            (PermissionMode::Readonly, ToolRisk::ReadOnly) => PermissionDecision::Allow,
            (PermissionMode::Readonly, _) => PermissionDecision::Deny,
            (PermissionMode::Default, _) => PermissionDecision::Ask,
            (PermissionMode::Trust, ToolRisk::Write | ToolRisk::ReadOnly) => {
                PermissionDecision::Allow
            }
            (PermissionMode::Trust, _) => PermissionDecision::Ask,
            (PermissionMode::Yolo, _) => PermissionDecision::Allow,
        }
    }
}

pub struct ApprovalRequest<'a> {
    pub agent: &'a str,
    pub session_id: &'a SessionId,
    pub call_id: &'a ToolCallId,
    pub tool: &'a str,
    pub arguments: &'a Value,
    pub cancellation: &'a CancellationToken,
    pub expires_at: std::time::Instant,
}

pub trait ApprovalResolver: Send + Sync {
    fn approve(&self, tool: &str, arguments: &Value) -> AgentResult<bool>;

    fn approve_request(&self, request: &ApprovalRequest<'_>) -> AgentResult<bool> {
        self.approve_for(
            request.agent,
            request.tool,
            request.arguments,
            request.cancellation,
        )
    }

    /// Collaboration binds the caller and cancellation token at dispatch.
    /// Hosts that wait for user input should observe this member's token.
    fn approve_for(
        &self,
        agent: &str,
        tool: &str,
        arguments: &Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        let _ = (agent, cancellation);
        self.approve(tool, arguments)
    }

    /// Explicit hook/permission-rule approval that must not take host
    /// auto-permit shortcuts such as sandbox-first shell commands.
    fn approve_explicit(&self, tool: &str, arguments: &Value) -> AgentResult<bool> {
        self.approve(tool, arguments)
    }

    fn approve_explicit_for(
        &self,
        agent: &str,
        tool: &str,
        arguments: &Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        let _ = (agent, cancellation);
        self.approve_explicit(tool, arguments)
    }
}

pub struct AllowAllApproval;

impl ApprovalResolver for AllowAllApproval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        Ok(true)
    }
}

impl<T: ApprovalResolver + ?Sized> ApprovalResolver for std::sync::Arc<T> {
    fn approve(&self, tool: &str, arguments: &Value) -> AgentResult<bool> {
        (**self).approve(tool, arguments)
    }

    fn approve_request(&self, request: &ApprovalRequest<'_>) -> AgentResult<bool> {
        (**self).approve_request(request)
    }

    fn approve_for(
        &self,
        agent: &str,
        tool: &str,
        arguments: &Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        (**self).approve_for(agent, tool, arguments, cancellation)
    }

    fn approve_explicit(&self, tool: &str, arguments: &Value) -> AgentResult<bool> {
        (**self).approve_explicit(tool, arguments)
    }

    fn approve_explicit_for(
        &self,
        agent: &str,
        tool: &str,
        arguments: &Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        (**self).approve_explicit_for(agent, tool, arguments, cancellation)
    }
}

pub struct DenyAllApproval;

impl ApprovalResolver for DenyAllApproval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_modes_decide_tool_risk() {
        let readonly = PermissionPolicy::new(PermissionMode::Readonly);
        assert_eq!(
            readonly.decide(ToolRisk::ReadOnly),
            PermissionDecision::Allow
        );
        assert_eq!(readonly.decide(ToolRisk::Write), PermissionDecision::Deny);

        let trusted = PermissionPolicy::new(PermissionMode::Trust);
        assert_eq!(trusted.decide(ToolRisk::Write), PermissionDecision::Allow);
        assert_eq!(
            trusted.decide(ToolRisk::Destructive),
            PermissionDecision::Ask
        );
        assert_eq!(trusted.decide(ToolRisk::Shell), PermissionDecision::Ask);

        let default = PermissionPolicy::new(PermissionMode::Default);
        assert_eq!(default.decide(ToolRisk::ReadOnly), PermissionDecision::Ask);
    }
}
