//! `company.task.pull_request` tool: create, link, sync and close the GitHub
//! pull request bound to a company task.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::github_flow::{self, CreatePullRequestInput};
use super::model::TaskId;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const NAME: &str = "company.task.pull_request";

const PARAMETERS: &[&str] = &[
    "action",
    "task_id",
    "title",
    "body",
    "commit_message",
    "base_ref",
    "draft",
    "reference",
];

pub struct TaskPullRequestTool;

impl Tool<CompanyPermissionContext> for TaskPullRequestTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Integrate a company task with GitHub pull requests. Actions: create (commit/push the task worktree branch and open a PR), link (bind an existing PR number/URL whose head branch matches the task branch), sync (refresh PR state; a merged PR completes the task), close (close an open PR). Requires company.task.github and gh authentication.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create", "link", "sync", "close"]},
                    "task_id": {"type": "string"},
                    "title": {"type": "string", "description": "PR title for create; defaults to the task title."},
                    "body": {"type": "string", "description": "PR body for create."},
                    "commit_message": {"type": "string", "description": "Commit message used before create; defaults to the PR title."},
                    "base_ref": {"type": "string", "description": "Base branch for create; defaults to project default branch."},
                    "draft": {"type": "boolean", "description": "Create the PR as draft."},
                    "reference": {"type": "string", "description": "Existing PR number, #number or GitHub PR URL for link."}
                },
                "required": ["action", "task_id"],
                "additionalProperties": false
            }),
            risk: ToolRisk::Shell,
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::TASK_GITHUB).ok()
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
        execute(ctx, arguments)
    }
}

fn execute(ctx: &mut CompanyPermissionContext, arguments: &Value) -> AgentResult<String> {
    let object = arguments
        .as_object()
        .ok_or_else(|| invalid("arguments must be an object"))?;
    check_keys(object)?;
    let action = required_str(object, "action")?;
    let task_id =
        TaskId::parse(required_str(object, "task_id")?).map_err(|_| invalid("invalid task_id"))?;
    let root = ctx.workspace.config_root.clone();
    let task = match action {
        "create" => {
            let title = optional_str(object, "title")?;
            let body = optional_str(object, "body")?;
            let commit_message = optional_str(object, "commit_message")?;
            let base_ref = optional_str(object, "base_ref")?;
            let draft = optional_bool(object, "draft")?.unwrap_or(false);
            let input = CreatePullRequestInput {
                title: title.as_deref(),
                body: body.as_deref(),
                commit_message: commit_message.as_deref(),
                base_ref: base_ref.as_deref(),
                draft,
            };
            github_flow::create_pull_request(&root, task_id, &input).map_err(tool_error)?
        }
        "link" => {
            let reference = required_str(object, "reference")?;
            github_flow::link_pull_request(&root, task_id, reference).map_err(tool_error)?
        }
        "sync" => github_flow::sync_pull_request(&root, task_id).map_err(tool_error)?,
        "close" => github_flow::close_pull_request(&root, task_id).map_err(tool_error)?,
        _ => return Err(invalid("unsupported action")),
    };
    let detail = task
        .pull_request()
        .map(|link| {
            format!(
                "pr={}#{} state={:?} sha={}",
                link.repository, link.number, link.state, link.head_sha
            )
        })
        .unwrap_or_default();
    if let Err(error) = ctx.permissions.record_audit(
        &ctx.actor,
        &format!("task:{task_id}"),
        &format!("task.pr.{action}"),
        Some(capabilities::TASK_GITHUB),
        Some(&detail),
    ) {
        return Err(tool_error(error));
    }
    serde_json::to_string(&json!({"task": task}))
        .map_err(|error| invalid(&format!("serialize result: {error}")))
}

fn check_keys(object: &Map<String, Value>) -> AgentResult<()> {
    if object.keys().any(|key| !PARAMETERS.contains(&key.as_str())) {
        return Err(invalid("unexpected argument field"));
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_str(object: &Map<String, Value>, key: &str) -> AgentResult<Option<String>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.trim().to_owned())),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn optional_bool(object: &Map<String, Value>, key: &str) -> AgentResult<Option<bool>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid(&format!("{key} must be a boolean"))),
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

fn tool_error(error: pg_error::AppError) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: error.to_string(),
    }
}
