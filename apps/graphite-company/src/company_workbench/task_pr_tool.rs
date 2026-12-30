//! `company.task.pull_request` tool: create, link, sync and close the GitHub
//! pull request bound to a company task.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::github_flow::{self, CreatePullRequestInput};
use super::model::TaskId;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const NAME: &str = "company.task.pull_request";

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskPullRequestArgs {
    pub action: String,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "PR title for create; defaults to the task title.")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "PR body for create.")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Commit message used before create; defaults to the PR title.")]
    pub commit_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Base branch for create; defaults to project default branch.")]
    pub base_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Create the PR as draft.")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Existing PR number, #number or GitHub PR URL for link.")]
    pub reference: Option<String>,
}

pub struct TaskPullRequestTool;

impl Tool<CompanyPermissionContext> for TaskPullRequestTool {
    type Args = TaskPullRequestArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Integrate a company task with GitHub pull requests. Actions: create (commit/push the task worktree branch and open a PR), link (bind an existing PR number/URL whose head branch matches the task branch), sync (refresh PR state; a merged PR completes the task), close (close an open PR). Requires company.task.github and gh authentication.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create", "link", "sync", "close"],
                    "description": "create: commit/push task worktree branch and open a PR; link: bind an existing PR reference (requires reference); sync: refresh PR state; close: close the open PR."
                },
                "task_id": {"type": "string", "description": "Company task id."},
                "title": {"type": "string", "description": "PR title for create; defaults to task title."},
                "body": {"type": "string", "description": "PR body for create."},
                "commit_message": {"type": "string", "description": "Commit message used before create; defaults to PR title."},
                "base_ref": {"type": "string", "description": "Base branch for create; defaults to project default branch."},
                "draft": {"type": "boolean", "description": "Create the PR as draft."},
                "reference": {"type": "string", "description": "Existing PR number, #number or GitHub PR URL for action=link."}
            },
            "required": ["action", "task_id"],
            "oneOf": [
                {"properties": {"action": {"enum": ["create"]}}, "required": ["action", "task_id"]},
                {"properties": {"action": {"enum": ["link"]}}, "required": ["action", "task_id", "reference"]},
                {"properties": {"action": {"enum": ["sync"]}}, "required": ["action", "task_id"]},
                {"properties": {"action": {"enum": ["close"]}}, "required": ["action", "task_id"]}
            ],
            "additionalProperties": false
        })
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Shell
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
        args: TaskPullRequestArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        execute(ctx, args).map(ToolOutput::json)
    }
}

fn execute(ctx: &mut CompanyPermissionContext, args: TaskPullRequestArgs) -> AgentResult<Value> {
    let action = args.action.trim();
    let task_id_text = args.task_id.trim();
    if task_id_text.is_empty() {
        return Err(invalid("task_id must be a non-empty string"));
    }
    let task_id = TaskId::parse(task_id_text).map_err(|_| invalid("invalid task_id"))?;
    let root = ctx.workspace.config_root.clone();
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let title = clean(args.title.as_deref());
    let body = clean(args.body.as_deref());
    let commit_message = clean(args.commit_message.as_deref());
    let base_ref = clean(args.base_ref.as_deref());
    let reference = clean(args.reference.as_deref());
    let task = match action {
        "create" => {
            let input = CreatePullRequestInput {
                title: title.as_deref(),
                body: body.as_deref(),
                commit_message: commit_message.as_deref(),
                base_ref: base_ref.as_deref(),
                draft: args.draft.unwrap_or(false),
            };
            github_flow::create_pull_request(&root, task_id, &input).map_err(tool_error)?
        }
        "link" => {
            let reference = reference
                .as_deref()
                .ok_or_else(|| invalid("reference must be a non-empty string"))?;
            github_flow::link_pull_request(&root, task_id, reference).map_err(tool_error)?
        }
        "sync" => github_flow::sync_pull_request(&root, task_id).map_err(tool_error)?,
        "close" => github_flow::close_pull_request(&root, task_id).map_err(tool_error)?,
        _ => {
            return Err(invalid(
                "unsupported action; valid actions: create, link, sync, close",
            ));
        }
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
    Ok(json!({"task": task}))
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
