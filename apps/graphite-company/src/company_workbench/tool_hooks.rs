//! Tool preflight/postflight wiring for project permission rules and hooks.

use std::path::{Path, PathBuf};

use pg_agent_core::{AgentError, AgentResult, ToolInvocation, ToolPreflight};
use serde_json::Value;

fn workspace_for_call(call: &ToolInvocation<'_>) -> Option<PathBuf> {
    for key in ["workspace", "repo"] {
        if let Some(path) = call
            .arguments
            .get(key)
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
        {
            return Some(path);
        }
    }
    None
}

fn permission_decision_for(
    name: &str,
    arguments: &Value,
    session_id: &str,
) -> Option<pg_shell::PolicyDecision> {
    if name == "developer.terminal.send" {
        let terminal_id = arguments
            .get("terminal_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let command = arguments
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("");
        return pg_shell::terminal::list(session_id)
            .into_iter()
            .find(|info| info.terminal_id == terminal_id)
            .and_then(|info| super::permission_config::evaluate_bash_from(&info.cwd, command));
    }
    super::permission_config::evaluate_tool_call(name, arguments)
}

fn permission_preflight(decision: &pg_shell::PolicyDecision) -> Option<ToolPreflight> {
    match decision.action {
        pg_shell::RuleAction::Deny => Some(ToolPreflight::Deny(format!(
            "PERMISSION_DENIED: {} ({:?})",
            decision.reason, decision.provenance
        ))),
        pg_shell::RuleAction::Ask => Some(ToolPreflight::Ask(format!(
            "PERMISSION_APPROVAL: {} ({:?})",
            decision.reason, decision.provenance
        ))),
        pg_shell::RuleAction::Allow => None,
    }
}

pub(super) fn preflight(config_root: &Path, call: &ToolInvocation<'_>) -> ToolPreflight {
    let mut permission =
        permission_decision_for(call.name, call.arguments, call.session_id.as_str());
    if let Some(decision) = &permission
        && decision.action == pg_shell::RuleAction::Deny
    {
        return permission_preflight(decision).expect("deny maps to preflight denial");
    }
    let workspace = workspace_for_call(call);
    let hooks = super::hooks::load_runtime(config_root, workspace.as_deref());
    if hooks.runnable_count(pg_hooks::HookEvent::PreToolUse, Some(call.name)) > 0 {
        let result =
            hooks.dispatch_pre_tool(call.name, call.arguments.clone(), call.session_id.as_str());
        match result.decision {
            pg_hooks::HookDecision::Deny(reason) => {
                return ToolPreflight::Deny(format!("HOOK_DENIED: {reason}"));
            }
            pg_hooks::HookDecision::Ask(reason) => {
                return ToolPreflight::Ask(format!("HOOK_APPROVAL: {reason}"));
            }
            pg_hooks::HookDecision::Allow => {
                let context = (!result.additional_context.is_empty())
                    .then(|| result.additional_context.join("\n"));
                if let Some(arguments) = result.updated_input {
                    permission =
                        permission_decision_for(call.name, &arguments, call.session_id.as_str());
                    if let Some(decision) = &permission
                        && let Some(blocked) = permission_preflight(decision)
                    {
                        return blocked;
                    }
                    return ToolPreflight::Updated { arguments, context };
                }
                if let Some(decision) = &permission
                    && let Some(blocked) = permission_preflight(decision)
                {
                    return blocked;
                }
                return match context {
                    Some(context) => ToolPreflight::AllowWithContext(context),
                    None => ToolPreflight::Allow,
                };
            }
        }
    }
    if let Some(decision) = &permission
        && let Some(blocked) = permission_preflight(decision)
    {
        return blocked;
    }
    ToolPreflight::Allow
}

pub(super) fn postflight(
    config_root: &Path,
    call: &ToolInvocation<'_>,
    output: AgentResult<String>,
) -> AgentResult<String> {
    let workspace = workspace_for_call(call);
    let hooks = super::hooks::load_runtime(config_root, workspace.as_deref());
    if hooks.runnable_count(pg_hooks::HookEvent::PostToolUse, Some(call.name)) == 0 {
        return output;
    }
    let result =
        hooks.dispatch_post_tool(call.name, call.arguments.clone(), call.session_id.as_str());
    match result.decision {
        pg_hooks::HookDecision::Deny(reason) => {
            return Err(AgentError::ToolFailed {
                name: call.name.into(),
                message: format!("HOOK_DENIED: {reason}"),
            });
        }
        pg_hooks::HookDecision::Ask(reason) => {
            return Err(AgentError::ToolFailed {
                name: call.name.into(),
                message: format!("HOOK_APPROVAL_REQUIRED: {reason}"),
            });
        }
        pg_hooks::HookDecision::Allow => {}
    }
    let context = result.additional_context.join("\n");
    if context.is_empty() {
        output
    } else {
        output.map(|text| format!("{text}\n\n[hook context]\n{context}"))
    }
}
