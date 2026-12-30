//! `developer.shell` and background job tools: run commands in a registered
//! project workspace. The workspace must be a registered active project root or
//! one of its linked worktrees; `workdir` is a relative subdirectory inside it.
//! Safety relies on the shell capability, command-level policy, `ToolRisk`
//! approval and change-prefer-worktree guidance.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_shell::jobs::{self, JobStatus};
use pg_shell::{
    LocalShell, SandboxMode, ShellDecision, ShellError, ShellOutput, ShellPolicy, ShellRequest,
};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec, ToolProgress};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

use super::code_tool::{current_mode, jailed_path, resolve_workspace, sandbox_denied};
use super::developer_output::{
    CommandDiagnosis, JobKillOutput, JobListOutput, JobStatusOutput, JobSummaryOutput,
    ShellBackgroundOutput, ShellCommandOutput, ShellToolOutput,
};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

const NAME: &str = "developer.shell";
const DEFAULT_TIMEOUT_SECS: u64 = 120;
const MAX_TIMEOUT_SECS: u64 = 3600;
const AUDIT_COMMAND_CHARS: usize = 200;

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShellArgs {
    #[schemars(description = "Registered active project root path or linked worktree path.")]
    pub workspace: String,
    #[schemars(description = "Shell command to execute.")]
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 3600))]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_in_background: Option<bool>,
}

pub struct ShellTool;

impl Tool<CompanyPermissionContext> for ShellTool {
    type Args = ShellArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Run one shell command in a registered project root or linked worktree (fresh shell each call; pass workdir instead of cd). Safe read-only commands skip approval; others need approval. Non-zero exits may include a diagnosis hint; follow it instead of retrying with different arguments. Output keeps the last 2000 lines/50KB with full log path when truncated. run_in_background=true returns {job_id,status} (see developer.job.*).".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Shell
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::DEVELOPER_SHELL).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: schema_for_type::<ShellToolOutput>(),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: ShellArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let workspace_arg = args.workspace.trim();
        if workspace_arg.is_empty() {
            return Err(invalid("workspace must be a non-empty string"));
        }
        let command = args.command.trim();
        if command.is_empty() {
            return Err(invalid("command must be a non-empty string"));
        }
        let description = args
            .description
            .as_deref()
            .map(str::trim)
            .unwrap_or_default();
        let timeout_secs = match args.timeout_secs {
            None => DEFAULT_TIMEOUT_SECS,
            Some(seconds) if (1..=MAX_TIMEOUT_SECS).contains(&seconds) => seconds,
            Some(_) => {
                return Err(invalid(&format!(
                    "timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"
                )));
            }
        };
        let background = args.run_in_background.unwrap_or(false);
        let output = (|| -> AgentResult<String> {
            call.emit_progress(ToolProgress::text(format!(
                "开始执行命令：{}",
                command.chars().take(120).collect::<String>()
            )));
            let workspace = resolve_workspace(ctx, workspace_arg)?;
            let workdir = args.workdir.as_deref().unwrap_or("");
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
            let request = ShellRequest::new(command, dir)
                .with_timeout(Some(Duration::from_secs(timeout_secs)));
            if background {
                let job_id = jobs::start(&shell, &request, call.session_id)
                    .map_err(|error| failed(error.to_string()))?;
                super::code_tool::clear_session(call.session_id);
                audit(
                    ctx,
                    &target,
                    &audit_detail(command, description, "background", decision, None, false),
                );
                return serialize_output(
                    NAME,
                    &ShellBackgroundOutput {
                        job_id,
                        status: "running".into(),
                    },
                );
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
                    serialize_output(NAME, &shell_command_output(&output))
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
        })()?;
        Ok(ToolOutput::Text(output))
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
                "Read output tail, status and exit code of a background job in this session."
            }
            Self::List => {
                "List background jobs in this session with command, cwd, status and elapsed seconds."
            }
            Self::Kill => "Kill a running background job in this session and its process tree.",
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

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ShellJobArgs {
    Output(JobOutputArgs),
    List(JobListArgs),
    Kill(JobKillArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobOutputArgs {
    pub job_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobListArgs {}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobKillArgs {
    pub job_id: String,
}

impl Tool<CompanyPermissionContext> for ShellJobTool {
    type Args = ShellJobArgs;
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
                JobOp::Output => schema_for_type::<JobStatusOutput>(),
                JobOp::List => schema_for_type::<JobListOutput>(),
                JobOp::Kill => schema_for_type::<JobKillOutput>(),
            },
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<ShellJobArgs> {
        match self.op {
            JobOp::Output => serde_json::from_value::<JobOutputArgs>(arguments)
                .map(ShellJobArgs::Output)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            JobOp::List => serde_json::from_value::<JobListArgs>(arguments)
                .map(ShellJobArgs::List)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            JobOp::Kill => serde_json::from_value::<JobKillArgs>(arguments)
                .map(ShellJobArgs::Kill)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: ShellJobArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match args {
            ShellJobArgs::Output(args) => {
                let job_id = args.job_id.trim();
                if job_id.is_empty() {
                    return Err(invalid("job_id must be a non-empty string"));
                }
                let output = jobs::output(job_id, call.session_id)
                    .map_err(|error| failed(error.to_string()))?;
                let (status, exit_code) = job_status(output.status);
                let diagnosis = command_diagnosis(exit_code, &output.output);
                let value = JobStatusOutput {
                    job_id: output.job_id,
                    status: status.to_owned(),
                    exit_code,
                    output: output.output,
                    truncated: output.truncated,
                    full_output_path: output
                        .full_output_path
                        .as_ref()
                        .map(|path| path.display().to_string()),
                    diagnosis,
                };
                serde_json::to_value(value).map_err(|error| serialize_error(NAME, error))?
            }
            ShellJobArgs::List(_) => {
                let jobs = jobs::list(call.session_id)
                    .into_iter()
                    .map(|summary| {
                        let (status, _) = job_status(summary.status);
                        JobSummaryOutput {
                            job_id: summary.job_id,
                            command: summary.command,
                            cwd: summary.cwd.display().to_string(),
                            status: status.to_owned(),
                            elapsed_secs: summary.elapsed_secs,
                        }
                    })
                    .collect();
                serde_json::to_value(JobListOutput { jobs })
                    .map_err(|error| serialize_error(NAME, error))?
            }
            ShellJobArgs::Kill(args) => {
                let job_id = args.job_id.trim();
                if job_id.is_empty() {
                    return Err(invalid("job_id must be a non-empty string"));
                }
                let summary = jobs::kill(job_id, call.session_id)
                    .map_err(|error| failed(error.to_string()))?;
                let (status, _) = job_status(summary.status);
                audit_action(
                    ctx,
                    &format!("job:{job_id}"),
                    "shell.job.kill",
                    &format!("status={status}"),
                );
                serde_json::to_value(JobKillOutput {
                    job_id: summary.job_id,
                    status: status.to_owned(),
                })
                .map_err(|error| serialize_error(NAME, error))?
            }
        };
        Ok(ToolOutput::json(value))
    }
}

fn job_status(status: JobStatus) -> (&'static str, Option<i32>) {
    match status {
        JobStatus::Running => ("running", None),
        JobStatus::Exited { exit_code } => ("exited", Some(exit_code)),
        JobStatus::Killed => ("killed", None),
    }
}

fn serialize_error(name: &str, error: serde_json::Error) -> AgentError {
    AgentError::ToolFailed {
        name: name.to_owned(),
        message: format!("serialize tool output: {error}"),
    }
}

fn serialize_output<T: Serialize>(name: &str, value: &T) -> AgentResult<String> {
    serde_json::to_string(value).map_err(|error| serialize_error(name, error))
}

fn command_diagnosis(exit_code: Option<i32>, output: &str) -> Option<CommandDiagnosis> {
    if exit_code == Some(0) {
        return None;
    }
    pg_shell::diagnose_failure(output).map(|diagnosis| CommandDiagnosis {
        kind: diagnosis.kind.to_owned(),
        hint: diagnosis.hint.to_owned(),
    })
}

fn shell_command_output(output: &ShellOutput) -> ShellCommandOutput {
    ShellCommandOutput {
        exit_code: output.exit_code,
        output: output.output.clone(),
        truncated: output.truncated,
        full_output_path: output
            .full_output_path
            .as_ref()
            .map(|path| path.display().to_string()),
        wall_time_seconds: output.wall_time_secs,
        diagnosis: command_diagnosis(output.exit_code, &output.output),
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
