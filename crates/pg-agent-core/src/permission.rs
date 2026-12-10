use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AgentResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRisk {
    #[default]
    ReadOnly,
    Write,
    Shell,
    Network,
    Unknown,
}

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

pub trait ApprovalResolver: Send + Sync {
    fn approve(&self, tool: &str, arguments: &Value) -> AgentResult<bool>;
}

pub struct AllowAllApproval;

impl ApprovalResolver for AllowAllApproval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        Ok(true)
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
        assert_eq!(trusted.decide(ToolRisk::Shell), PermissionDecision::Ask);

        let default = PermissionPolicy::new(PermissionMode::Default);
        assert_eq!(default.decide(ToolRisk::ReadOnly), PermissionDecision::Ask);
    }
}
