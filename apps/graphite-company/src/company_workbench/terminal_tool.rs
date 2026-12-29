//! Persistent shell terminal tools (`developer.terminal.*`).

use std::time::Duration;

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_shell::{LocalShell, SandboxMode, ShellDecision, ShellError, ShellPolicy, terminal};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::code_tool::{
    clear_session, current_mode, jailed_path, resolve_workspace, sandbox_denied,
};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;
use super::shell_tool::{append_output, audit_action};

const DEFAULT_TIMEOUT_SECS: u64 = 120;
const MAX_TIMEOUT_SECS: u64 = 3600;
const AUDIT_COMMAND_CHARS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalOp {
    Open,
    Send,
    Close,
    List,
}

impl TerminalOp {
    pub const ALL: [Self; 4] = [Self::Open, Self::Send, Self::Close, Self::List];

    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "developer.terminal.open",
            Self::Send => "developer.terminal.send",
            Self::Close => "developer.terminal.close",
            Self::List => "developer.terminal.list",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Open | Self::Send => ToolRisk::Shell,
            Self::Close => ToolRisk::Write,
            Self::List => ToolRisk::ReadOnly,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Open => {
                "Open a persistent shell terminal (bash/sh; PowerShell in the Windows sandbox, Git Bash/PowerShell/cmd when unrestricted) in a registered project root or linked worktree; environment variables and cd persist across developer.terminal.send calls. Requires developer.shell and approval."
            }
            Self::Send => {
                "Run one command in a persistent terminal opened by this session and return exit_code/output/truncated/full_output_path. Safe read-only commands allowed by the shell policy run without approval; denied commands are rejected; read-only sandbox mode only allows policy-allowed read-only commands. Requires developer.shell."
            }
            Self::Close => {
                "Close a persistent terminal owned by this session and terminate its process tree. Requires developer.shell."
            }
            Self::List => {
                "List persistent terminals owned by this session. Requires developer.shell."
            }
        }
    }

    fn parameters(self) -> Value {
        let workspace = json!({"type": "string", "description": "Registered active project root path or linked worktree path."});
        match self {
            Self::Open => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "workdir": {"type": "string", "description": "Relative subdirectory under workspace; defaults to the workspace root."},
                    "description": {"type": "string", "description": "Short human-readable summary shown in audit records."}
                },
                "required": ["workspace"],
                "additionalProperties": false
            }),
            Self::Send => json!({
                "type": "object",
                "properties": {
                    "terminal_id": {"type": "string"},
                    "command": {"type": "string"},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT_SECS},
                    "description": {"type": "string"}
                },
                "required": ["terminal_id", "command"],
                "additionalProperties": false
            }),
            Self::Close => json!({
                "type": "object",
                "properties": {"terminal_id": {"type": "string"}},
                "required": ["terminal_id"],
                "additionalProperties": false
            }),
            Self::List => json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        }
    }
}

pub struct TerminalTool {
    op: TerminalOp,
}

impl TerminalTool {
    pub fn all() -> Vec<Self> {
        TerminalOp::ALL.into_iter().map(|op| Self { op }).collect()
    }
}

impl Tool<CompanyPermissionContext> for TerminalTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::DEVELOPER_SHELL).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let value = match self.op {
            TerminalOp::Open => open(ctx, call, object)?,
            TerminalOp::Send => send(ctx, call, object)?,
            TerminalOp::Close => close(ctx, call, object)?,
            TerminalOp::List => {
                check_keys(object, &[])?;
                let terminals: Vec<Value> = terminal::list(call.session_id)
                    .into_iter()
                    .map(|info| {
                        json!({
                            "terminal_id": info.terminal_id,
                            "shell": info.shell,
                            "cwd": info.cwd.display().to_string(),
                            "commands": info.commands,
                            "exited": info.exited
                        })
                    })
                    .collect();
                json!({"terminals": terminals})
            }
        };
        Ok(value.to_string())
    }
}

fn open(
    ctx: &mut CompanyPermissionContext,
    call: &ToolCall<'_>,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["workspace", "workdir", "description"])?;
    let workspace_arg = required_str(object, "workspace")?;
    let description = optional_str(object, "description")?.unwrap_or_default();
    let workspace = resolve_workspace(ctx, workspace_arg)?;
    let workdir = object.get("workdir").and_then(Value::as_str).unwrap_or("");
    let (dir, _) = jailed_path(&workspace, workdir, false)
        .map_err(|error| invalid(&format!("invalid workdir: {error}")))?;
    if !dir.is_dir() {
        return Err(invalid("workdir is not a directory"));
    }
    let shell = LocalShell::for_sandbox(current_mode(ctx, call.session_id), workspace.clone())
        .map_err(|error| failed(error.to_string()))?;
    let info =
        terminal::open(&shell, &dir, call.session_id).map_err(|error| failed(error.to_string()))?;
    audit_action(
        ctx,
        &format!("terminal:{}", info.terminal_id),
        "shell.terminal.open",
        &format!(
            "shell={} cwd={}{}",
            info.shell,
            dir.display(),
            if description.trim().is_empty() {
                String::new()
            } else {
                format!(
                    " description={}",
                    description.trim().chars().take(80).collect::<String>()
                )
            }
        ),
    );
    Ok(json!({
        "terminal_id": info.terminal_id,
        "shell": info.shell,
        "cwd": dir.display().to_string()
    }))
}

fn send(
    ctx: &mut CompanyPermissionContext,
    call: &ToolCall<'_>,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(
        object,
        &["terminal_id", "command", "timeout_secs", "description"],
    )?;
    let terminal_id = required_str(object, "terminal_id")?;
    let command = required_str(object, "command")?;
    if command.trim().is_empty() {
        return Err(invalid("command must be a non-empty string"));
    }
    let description = optional_str(object, "description")?.unwrap_or_default();
    let timeout_secs = timeout_secs(object)?;
    let target = format!("terminal:{terminal_id}");
    let decision = ShellPolicy::default().evaluate(command);
    if decision == ShellDecision::Deny {
        audit_action(
            ctx,
            &target,
            "shell.terminal.send",
            &detail(command, description, "policy-denied", decision, None, false),
        );
        return Err(failed(
            "SHELL_POLICY_DENIED: command denied by shell policy",
        ));
    }
    if current_mode(ctx, call.session_id) == SandboxMode::ReadOnly
        && decision != ShellDecision::Allow
    {
        audit_action(
            ctx,
            &target,
            "shell.terminal.send",
            &detail(
                command,
                description,
                "sandbox-denied",
                decision,
                None,
                false,
            ),
        );
        return Err(sandbox_denied(
            "read-only sandbox mode only allows policy-allowed read-only commands",
        ));
    }
    let timeout = Duration::from_secs(timeout_secs);
    let result = terminal::send(
        terminal_id,
        call.session_id,
        command,
        Some(timeout),
        &|| call.cancellation.is_cancelled(),
    );
    clear_session(call.session_id);
    match result {
        Ok(output) => {
            audit_action(
                ctx,
                &target,
                "shell.terminal.send",
                &detail(
                    command,
                    description,
                    "ok",
                    decision,
                    output.exit_code,
                    output.truncated,
                ),
            );
            Ok(json!({
                "terminal_id": output.terminal_id,
                "exit_code": output.exit_code,
                "output": output.output,
                "truncated": output.truncated,
                "full_output_path": output.full_output_path.as_ref().map(|path| path.display().to_string()),
                "wall_time_seconds": output.wall_time_secs
            }))
        }
        Err(ShellError::Cancelled { output }) => {
            audit_action(
                ctx,
                &target,
                "shell.terminal.send",
                &detail(
                    command,
                    description,
                    "cancelled",
                    decision,
                    output.exit_code,
                    output.truncated,
                ),
            );
            Err(AgentError::Cancelled)
        }
        Err(ShellError::TimedOut { timeout, output }) => {
            audit_action(
                ctx,
                &target,
                "shell.terminal.send",
                &detail(
                    command,
                    description,
                    "timeout",
                    decision,
                    output.exit_code,
                    output.truncated,
                ),
            );
            let mut message = format!("command timed out after {}s", timeout.as_secs_f64());
            append_output(&mut message, &output);
            Err(failed(message))
        }
        Err(ShellError::EmptyCommand) => Err(invalid("command must be a non-empty string")),
        Err(ShellError::InvalidCwd(path)) => Err(invalid(&format!(
            "working directory does not exist: {}",
            path.display()
        ))),
        Err(error @ (ShellError::Spawn(_) | ShellError::Io(_))) => Err(failed(error.to_string())),
    }
}

fn close(
    ctx: &mut CompanyPermissionContext,
    call: &ToolCall<'_>,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["terminal_id"])?;
    let terminal_id = required_str(object, "terminal_id")?;
    terminal::close(terminal_id, call.session_id).map_err(|error| failed(error.to_string()))?;
    audit_action(
        ctx,
        &format!("terminal:{terminal_id}"),
        "shell.terminal.close",
        "closed",
    );
    Ok(json!({"terminal_id": terminal_id, "closed": true}))
}

fn timeout_secs(object: &Map<String, Value>) -> AgentResult<u64> {
    match object.get("timeout_secs") {
        None => Ok(DEFAULT_TIMEOUT_SECS),
        Some(value) => value
            .as_u64()
            .filter(|seconds| (1..=MAX_TIMEOUT_SECS).contains(seconds))
            .ok_or_else(|| {
                invalid(&format!(
                    "timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"
                ))
            }),
    }
}

fn policy_name(decision: ShellDecision) -> &'static str {
    match decision {
        ShellDecision::Allow => "allow",
        ShellDecision::Ask => "ask",
        ShellDecision::Deny => "deny",
    }
}

fn detail(
    command: &str,
    description: &str,
    outcome: &str,
    decision: ShellDecision,
    exit_code: Option<i32>,
    truncated: bool,
) -> String {
    let summary: String = command
        .replace(['\n', '\r'], " ")
        .chars()
        .take(AUDIT_COMMAND_CHARS)
        .collect();
    let exit = exit_code
        .map(|code| code.to_string())
        .unwrap_or_else(|| "none".into());
    let described = if description.trim().is_empty() {
        String::new()
    } else {
        format!(
            " description={}",
            description.trim().chars().take(80).collect::<String>()
        )
    };
    format!(
        "outcome={outcome} policy={} exit={exit} truncated={truncated} command={summary}{described}",
        policy_name(decision)
    )
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("developer.terminal: {message}"))
}

fn failed(message: impl Into<String>) -> AgentError {
    AgentError::ToolFailed {
        name: "developer.terminal".into(),
        message: message.into(),
    }
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(&format!("unexpected argument field `{key}`")));
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<Option<&'a str>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(invalid(&format!("{key} must be a string"))),
    }
}
