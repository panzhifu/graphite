//! Persistent shell terminal tools (`developer.terminal.*`).

use std::time::Duration;

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_shell::{LocalShell, SandboxMode, ShellDecision, ShellError, ShellPolicy, terminal};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec, ToolProgress};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::code_tool::{
    clear_session, current_mode, jailed_path, resolve_workspace, sandbox_denied,
};
use super::developer_output::{
    TerminalCloseOutput, TerminalInfoOutput, TerminalListOutput, TerminalOpenOutput,
    TerminalSendOutput,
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
                "Open a persistent shell terminal in a registered project root or linked worktree; env and cwd persist across developer.terminal.send calls. Requires approval."
            }
            Self::Send => {
                "Run one command in a persistent terminal opened by this session; returns exit_code/output/truncated/full_output_path. Safe read-only commands skip approval; denied commands are rejected."
            }
            Self::Close => {
                "Close a persistent terminal owned by this session and terminate its process tree."
            }
            Self::List => "List persistent terminals owned by this session.",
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

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum TerminalArgs {
    Open(TerminalOpenArgs),
    Send(TerminalSendArgs),
    Close(TerminalCloseArgs),
    List(TerminalListArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalOpenArgs {
    #[schemars(description = "Registered active project root path or linked worktree path.")]
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalSendArgs {
    pub terminal_id: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 3600))]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalCloseArgs {
    pub terminal_id: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalListArgs {}

impl Tool<CompanyPermissionContext> for TerminalTool {
    type Args = TerminalArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.op.parameters()
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::DEVELOPER_SHELL).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: match self.op {
                TerminalOp::Open => schema_for_type::<TerminalOpenOutput>(),
                TerminalOp::Send => schema_for_type::<TerminalSendOutput>(),
                TerminalOp::Close => schema_for_type::<TerminalCloseOutput>(),
                TerminalOp::List => schema_for_type::<TerminalListOutput>(),
            },
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<TerminalArgs> {
        match self.op {
            TerminalOp::Open => serde_json::from_value::<TerminalOpenArgs>(arguments)
                .map(TerminalArgs::Open)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TerminalOp::Send => serde_json::from_value::<TerminalSendArgs>(arguments)
                .map(TerminalArgs::Send)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TerminalOp::Close => serde_json::from_value::<TerminalCloseArgs>(arguments)
                .map(TerminalArgs::Close)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TerminalOp::List => serde_json::from_value::<TerminalListArgs>(arguments)
                .map(TerminalArgs::List)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: TerminalArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let name = self.op.name();
        let value = match args {
            TerminalArgs::Open(args) => serialize_value(name, open(ctx, call, &args)?)?,
            TerminalArgs::Send(args) => {
                call.emit_progress(ToolProgress::text(format!(
                    "终端执行：{}",
                    args.command.chars().take(120).collect::<String>()
                )));
                serialize_value(name, send(ctx, call, &args)?)?
            }
            TerminalArgs::Close(args) => serialize_value(name, close(ctx, call, &args)?)?,
            TerminalArgs::List(_) => {
                let terminals = terminal::list(call.session_id)
                    .into_iter()
                    .map(|info| TerminalInfoOutput {
                        terminal_id: info.terminal_id,
                        shell: info.shell.to_owned(),
                        cwd: info.cwd.display().to_string(),
                        commands: info.commands,
                        exited: info.exited,
                    })
                    .collect();
                serialize_value(name, TerminalListOutput { terminals })?
            }
        };
        Ok(ToolOutput::json(value))
    }
}

fn serialize_value<T: Serialize>(name: &str, value: T) -> AgentResult<Value> {
    serde_json::to_value(value).map_err(|error| AgentError::ToolFailed {
        name: name.to_owned(),
        message: format!("serialize tool output: {error}"),
    })
}

fn open(
    ctx: &mut CompanyPermissionContext,
    call: &ToolCall<'_>,
    args: &TerminalOpenArgs,
) -> AgentResult<TerminalOpenOutput> {
    let workspace_arg = args.workspace.trim();
    if workspace_arg.is_empty() {
        return Err(invalid("workspace must be a non-empty string"));
    }
    let description = args.description.as_deref().unwrap_or_default();
    let workspace = resolve_workspace(ctx, workspace_arg)?;
    let workdir = args.workdir.as_deref().unwrap_or("");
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
    Ok(TerminalOpenOutput {
        terminal_id: info.terminal_id,
        shell: info.shell.to_owned(),
        cwd: dir.display().to_string(),
    })
}

fn send(
    ctx: &mut CompanyPermissionContext,
    call: &ToolCall<'_>,
    args: &TerminalSendArgs,
) -> AgentResult<TerminalSendOutput> {
    let terminal_id = args.terminal_id.trim();
    if terminal_id.is_empty() {
        return Err(invalid("terminal_id must be a non-empty string"));
    }
    let command = args.command.trim();
    if command.is_empty() {
        return Err(invalid("command must be a non-empty string"));
    }
    let description = args.description.as_deref().unwrap_or_default();
    let timeout_secs = match args.timeout_secs {
        None => DEFAULT_TIMEOUT_SECS,
        Some(seconds) if (1..=MAX_TIMEOUT_SECS).contains(&seconds) => seconds,
        Some(_) => {
            return Err(invalid(&format!(
                "timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"
            )));
        }
    };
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
            Ok(TerminalSendOutput {
                terminal_id: output.terminal_id,
                exit_code: output.exit_code,
                output: output.output,
                truncated: output.truncated,
                full_output_path: output
                    .full_output_path
                    .as_ref()
                    .map(|path| path.display().to_string()),
                wall_time_seconds: output.wall_time_secs,
            })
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
    args: &TerminalCloseArgs,
) -> AgentResult<TerminalCloseOutput> {
    let terminal_id = args.terminal_id.trim();
    if terminal_id.is_empty() {
        return Err(invalid("terminal_id must be a non-empty string"));
    }
    terminal::close(terminal_id, call.session_id).map_err(|error| failed(error.to_string()))?;
    audit_action(
        ctx,
        &format!("terminal:{terminal_id}"),
        "shell.terminal.close",
        "closed",
    );
    Ok(TerminalCloseOutput {
        terminal_id: terminal_id.to_owned(),
        closed: true,
    })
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
