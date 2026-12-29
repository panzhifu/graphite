//! `developer.shell` and background job tools: run commands in a registered
//! project workspace. The workspace must be a registered active project root or
//! one of its linked worktrees; `workdir` is a relative subdirectory inside it.
//! Safety relies on the shell capability, command-level policy, `ToolRisk`
//! approval and change-prefer-worktree guidance.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_shell::jobs::{self, JobStatus};
use pg_shell::{
    LocalShell, SandboxMode, ShellDecision, ShellError, ShellOutput, ShellPolicy, ShellRequest,
};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};
use std::time::Duration;

use super::code_tool::{current_mode, jailed_path, resolve_workspace, sandbox_denied};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

const NAME: &str = "developer.shell";
const DEFAULT_TIMEOUT_SECS: u64 = 120;
const MAX_TIMEOUT_SECS: u64 = 3600;
const AUDIT_COMMAND_CHARS: usize = 200;
const SHELL_PARAMETERS: &[&str] = &[
    "workspace",
    "command",
    "workdir",
    "description",
    "timeout_secs",
    "run_in_background",
];

pub struct ShellTool;

impl Tool<CompanyPermissionContext> for ShellTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Run one shell command in a registered project root or linked worktree. Each call starts a fresh shell (bash on POSIX; PowerShell/pwsh inside the Windows restricted-token sandbox, Git Bash only with danger-full-access); pass workdir instead of using cd. Safe read-only commands allowed by the shell policy run without approval; other commands require user approval. Non-zero exits may include a diagnosis hint for known sandbox/network limits; follow it instead of retrying with different arguments. Output is truncated to the last 2000 lines or 50KB; the full log path is returned when truncated. With run_in_background=true returns {job_id,status} and is read/killed via developer.job.*. Requires developer.shell.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "workspace": {"type": "string", "description": "Registered active project root path or linked worktree path."},
                    "command": {"type": "string", "description": "Shell command to execute."},
                    "workdir": {"type": "string", "description": "Relative subdirectory under workspace; defaults to the workspace root."},
                    "description": {"type": "string", "description": "Short human-readable summary shown in audit records."},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT_SECS, "description": "Timeout in seconds for foreground commands; defaults to 120 and is capped at 3600."},
                    "run_in_background": {"type": "boolean", "description": "Start the command as a background job and return its job_id immediately. Defaults to false."}
                },
                "required": ["workspace", "command"],
                "additionalProperties": false
            }),
            risk: ToolRisk::Shell,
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
        check_keys(object, SHELL_PARAMETERS)?;
        let workspace_arg = required_str(object, "workspace")?;
        let command = required_str(object, "command")?;
        if command.trim().is_empty() {
            return Err(invalid("command must be a non-empty string"));
        }
        let description = optional_str(object, "description")?.unwrap_or_default();
        let timeout_secs = timeout_secs(object)?;
        let background = optional_bool(object, "run_in_background", false)?;
        let workspace = resolve_workspace(ctx, workspace_arg)?;
        let workdir = object.get("workdir").and_then(Value::as_str).unwrap_or("");
        let (dir, _) = jailed_path(&workspace, workdir, false)
            .map_err(|error| invalid(&format!("invalid workdir: {error}")))?;
        if !dir.is_dir() {
            return Err(invalid("workdir is not a directory"));
        }
        let target = audit_target(&workspace, &dir);
        let decision = ShellPolicy::default().evaluate(command);
        if decision == ShellDecision::Deny {
            audit(
                ctx,
                &target,
                &audit_detail(command, description, "policy-denied", decision, None, false),
            );
            return Err(failed(
                "SHELL_POLICY_DENIED: command denied by shell policy",
            ));
        }
        let mode = current_mode(ctx, call.session_id);
        if mode == SandboxMode::ReadOnly && decision != ShellDecision::Allow {
            audit(
                ctx,
                &target,
                &audit_detail(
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
        let shell = LocalShell::for_sandbox(mode, workspace.clone())
            .map_err(|error| failed(error.to_string()))?;
        let request =
            ShellRequest::new(command, dir).with_timeout(Some(Duration::from_secs(timeout_secs)));
        if background {
            let job_id = jobs::start(&shell, &request, call.session_id)
                .map_err(|error| failed(error.to_string()))?;
            super::code_tool::clear_session(call.session_id);
            audit(
                ctx,
                &target,
                &audit_detail(command, description, "background", decision, None, false),
            );
            return Ok(json!({"job_id": job_id, "status": "running"}).to_string());
        }
        let result = shell.run(&request, &|| call.cancellation.is_cancelled());
        // Shell commands can change any file; drop observed versions so later
        // edits require a fresh read instead of trusting stale state.
        super::code_tool::clear_session(call.session_id);
        match result {
            Ok(output) => {
                audit(
                    ctx,
                    &target,
                    &audit_detail(
                        command,
                        description,
                        "ok",
                        decision,
                        output.exit_code,
                        output.truncated,
                    ),
                );
                Ok(success_json(&output).to_string())
            }
            Err(ShellError::Cancelled { output }) => {
                audit(
                    ctx,
                    &target,
                    &audit_detail(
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
                audit(
                    ctx,
                    &target,
                    &audit_detail(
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
                if let Some(diagnosis) = pg_shell::diagnose_failure(&output.output) {
                    message.push_str(&format!(
                        "\ndiagnosis[{}]: {}",
                        diagnosis.kind, diagnosis.hint
                    ));
                }
                Err(failed(message))
            }
            Err(ShellError::EmptyCommand) => Err(invalid("command must be a non-empty string")),
            Err(ShellError::InvalidCwd(path)) => Err(invalid(&format!(
                "working directory does not exist: {}",
                path.display()
            ))),
            Err(error @ (ShellError::Spawn(_) | ShellError::Io(_))) => {
                Err(failed(error.to_string()))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobOp {
    Output,
    List,
    Kill,
}

impl JobOp {
    pub const ALL: [Self; 3] = [Self::Output, Self::List, Self::Kill];

    pub fn name(self) -> &'static str {
        match self {
            Self::Output => "developer.job.output",
            Self::List => "developer.job.list",
            Self::Kill => "developer.job.kill",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Output | Self::List => ToolRisk::ReadOnly,
            Self::Kill => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Output => {
                "Read the current output tail and status of a background shell job started by this session. Requires developer.shell."
            }
            Self::List => {
                "List background shell jobs owned by this session with command, cwd, status and elapsed seconds. Requires developer.shell."
            }
            Self::Kill => {
                "Kill a running background shell job owned by this session and its process tree. Requires developer.shell."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Output | Self::Kill => json!({
                "type": "object",
                "properties": {"job_id": {"type": "string"}},
                "required": ["job_id"],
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

pub struct ShellJobTool {
    op: JobOp,
}

impl ShellJobTool {
    pub fn all() -> Vec<Self> {
        JobOp::ALL.into_iter().map(|op| Self { op }).collect()
    }
}

impl Tool<CompanyPermissionContext> for ShellJobTool {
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
            JobOp::Output => {
                check_keys(object, &["job_id"])?;
                let job_id = required_str(object, "job_id")?;
                let output = jobs::output(job_id, call.session_id)
                    .map_err(|error| failed(error.to_string()))?;
                let (status, exit_code) = job_status(output.status);
                let output_text = output.output;
                let mut value = json!({
                    "job_id": output.job_id,
                    "status": status,
                    "exit_code": exit_code,
                    "output": output_text,
                    "truncated": output.truncated,
                    "full_output_path": output.full_output_path.as_ref().map(|path| path.display().to_string())
                });
                attach_diagnosis(&mut value, exit_code, &output_text);
                value
            }
            JobOp::List => {
                check_keys(object, &[])?;
                let summaries: Vec<Value> = jobs::list(call.session_id)
                    .into_iter()
                    .map(|summary| {
                        let (status, _) = job_status(summary.status);
                        json!({
                            "job_id": summary.job_id,
                            "command": summary.command,
                            "cwd": summary.cwd.display().to_string(),
                            "status": status,
                            "elapsed_secs": summary.elapsed_secs
                        })
                    })
                    .collect();
                json!({"jobs": summaries})
            }
            JobOp::Kill => {
                check_keys(object, &["job_id"])?;
                let job_id = required_str(object, "job_id")?;
                let summary = jobs::kill(job_id, call.session_id)
                    .map_err(|error| failed(error.to_string()))?;
                let (status, _) = job_status(summary.status);
                audit_action(
                    ctx,
                    &format!("job:{job_id}"),
                    "shell.job.kill",
                    &format!("status={status}"),
                );
                json!({"job_id": summary.job_id, "status": status})
            }
        };
        Ok(value.to_string())
    }
}

fn job_status(status: JobStatus) -> (&'static str, Option<i32>) {
    match status {
        JobStatus::Running => ("running", None),
        JobStatus::Exited { exit_code } => ("exited", Some(exit_code)),
        JobStatus::Killed => ("killed", None),
    }
}

fn optional_bool(object: &Map<String, Value>, key: &str, default: bool) -> AgentResult<bool> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(&format!("{key} must be a boolean"))),
    }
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

fn success_json(output: &ShellOutput) -> Value {
    let mut value = json!({
        "exit_code": output.exit_code,
        "output": output.output,
        "truncated": output.truncated,
        "full_output_path": output.full_output_path.as_ref().map(|path| path.display().to_string()),
        "wall_time_seconds": output.wall_time_secs
    });
    attach_diagnosis(&mut value, output.exit_code, &output.output);
    value
}

/// Adds a structured environment/policy failure fact when the command exited
/// non-zero and its output matches a known sandbox or network signature.
fn attach_diagnosis(value: &mut Value, exit_code: Option<i32>, output: &str) {
    if exit_code == Some(0) {
        return;
    }
    if let Some(diagnosis) = pg_shell::diagnose_failure(output) {
        value["diagnosis"] = json!({"kind": diagnosis.kind, "hint": diagnosis.hint});
    }
}

pub(super) fn append_output(message: &mut String, output: &ShellOutput) {
    if !output.output.trim().is_empty() {
        message.push_str("\npartial output tail:\n");
        message.push_str(&output.output);
    }
    if let Some(path) = &output.full_output_path {
        message.push_str("\nfull output: ");
        message.push_str(&path.display().to_string());
    }
}

fn policy_name(decision: ShellDecision) -> &'static str {
    match decision {
        ShellDecision::Allow => "allow",
        ShellDecision::Ask => "ask",
        ShellDecision::Deny => "deny",
    }
}

fn audit_target(workspace: &std::path::Path, dir: &std::path::Path) -> String {
    let relative = dir.strip_prefix(workspace).unwrap_or(dir);
    let display = relative.to_string_lossy().replace('\\', "/");
    let display = if display.is_empty() {
        ".".into()
    } else {
        display
    };
    format!("workspace:{display}")
}

fn audit_detail(
    command: &str,
    description: &str,
    outcome: &str,
    decision: ShellDecision,
    exit_code: Option<i32>,
    truncated: bool,
) -> String {
    let summary = command.replace(['\n', '\r'], " ");
    let summary: String = summary.chars().take(AUDIT_COMMAND_CHARS).collect();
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

fn audit(ctx: &mut CompanyPermissionContext, target: &str, detail: &str) {
    audit_action(ctx, target, "shell.exec", detail);
}

pub(super) fn audit_action(
    ctx: &mut CompanyPermissionContext,
    target: &str,
    action: &str,
    detail: &str,
) {
    let _ = ctx.permissions.record_audit(
        &ctx.actor,
        target,
        action,
        Some(capabilities::DEVELOPER_SHELL),
        Some(detail),
    );
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

fn failed(message: impl Into<String>) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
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
