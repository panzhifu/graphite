//! Per-session shell sandbox mode persisted in `agent_company.db`, defaulting
//! to `GRAPHITE_SANDBOX_MODE` or `workspace-write`.

use pg_agent_core::AgentError;
use pg_shell::SandboxMode;

use super::workspace::invalid;
use crate::company_workbench::permission_tool::CompanyPermissionContext;

pub(crate) fn current_mode(ctx: &CompanyPermissionContext, session_id: &str) -> SandboxMode {
    let stored = ctx
        .permissions
        .sandbox_mode(session_id)
        .ok()
        .flatten()
        .or_else(|| ctx.permissions.default_sandbox_mode().ok().flatten());
    stored
        .and_then(|mode| SandboxMode::parse(&mode))
        .unwrap_or_else(SandboxMode::from_env)
}

pub(crate) fn denied(message: &str) -> AgentError {
    invalid(format!("SANDBOX_DENIED: {message}"))
}
