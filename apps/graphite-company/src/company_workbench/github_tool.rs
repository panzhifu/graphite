//! Generic GitHub CLI tools: search repositories/issues/code, list/view issues
//! and PRs, create issues and post comments. All calls go through local `gh`.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_github::{GhCli, GitHubClient, GitHubGenericOps, GitHubOps, GitHubRepo};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const QUERY_NAME: &str = "company.github.query";
pub const WRITE_NAME: &str = "company.github.write";

pub struct GithubQueryTool;
pub struct GithubWriteTool;

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GithubQueryArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_prs: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GithubWriteArgs {
    pub action: String,
    pub repository: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
}

impl Tool<CompanyPermissionContext> for GithubQueryTool {
    type Args = GithubQueryArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        QUERY_NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Read GitHub through the local gh CLI. Valid actions: search_repositories (query), search_issues (query, optional include_prs), search_code (query), list_issues (repository, optional state/search), view_issue (repository, number), list_pull_requests (repository, optional state/search), view_pull_request (repository, number). Requires company.github.read.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "search_repositories",
                        "search_issues",
                        "search_code",
                        "list_issues",
                        "view_issue",
                        "list_pull_requests",
                        "view_pull_request"
                    ],
                    "description": "search_repositories/search_issues/search_code require query. list_issues/list_pull_requests/view_issue/view_pull_request require repository; view_* also require number."
                },
                "query": {"type": "string", "description": "Search query for search_* actions."},
                "repository": {"type": "string", "description": "GitHub repository owner/name or URL. Required for list_* and view_*."},
                "number": {"type": "integer", "minimum": 1, "description": "Issue/PR number for view_issue or view_pull_request."},
                "state": {"type": "string", "description": "State filter for list issues/PRs (open, closed, all; PRs also merged)."},
                "search": {"type": "string", "description": "Optional keyword filter for list issues/PRs."},
                "include_prs": {"type": "boolean", "description": "Include pull requests in search_issues results."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "Maximum results (default 20)."}
            },
            "required": ["action"],
            "oneOf": [
                {"properties": {"action": {"enum": ["search_repositories", "search_issues", "search_code"]}}, "required": ["action", "query"]},
                {"properties": {"action": {"enum": ["list_issues", "list_pull_requests"]}}, "required": ["action", "repository"]},
                {"properties": {"action": {"enum": ["view_issue", "view_pull_request"]}}, "required": ["action", "repository", "number"]}
            ],
            "additionalProperties": false
        })
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::GITHUB_READ).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        _ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: GithubQueryArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let client = GitHubClient::new(GhCli::new());
        let value = query_typed(&args, &client)?;
        Ok(ToolOutput::json(value))
    }
}

impl Tool<CompanyPermissionContext> for GithubWriteTool {
    type Args = GithubWriteArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        WRITE_NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Write to GitHub through the local gh CLI. Valid actions: create_issue (repository, title, optional body/labels); comment_issue (repository, number, body); comment_pull_request (repository, number, body). Requires company.github.write and user approval.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create_issue", "comment_issue", "comment_pull_request"],
                    "description": "create_issue requires repository and title (body/labels optional); comment_issue and comment_pull_request require repository, number and body."
                },
                "repository": {"type": "string", "description": "GitHub repository owner/name or URL."},
                "number": {"type": "integer", "minimum": 1, "description": "Issue or pull request number for comment actions."},
                "title": {"type": "string", "description": "Issue title for create_issue."},
                "body": {"type": "string", "description": "Issue/comment body; required for comment actions."},
                "labels": {"type": "array", "items": {"type": "string"}, "description": "Optional labels for create_issue."}
            },
            "required": ["action", "repository"],
            "oneOf": [
                {"properties": {"action": {"enum": ["create_issue"]}}, "required": ["action", "repository", "title"]},
                {"properties": {"action": {"enum": ["comment_issue", "comment_pull_request"]}}, "required": ["action", "repository", "number", "body"]}
            ],
            "additionalProperties": false
        })
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Network
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::GITHUB_WRITE).ok()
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
        args: GithubWriteArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let client = GitHubClient::new(GhCli::new());
        let value = write_typed(ctx, &args, &client)?;
        Ok(ToolOutput::json(value))
    }
}

fn query_typed<G: GitHubOps + GitHubGenericOps>(
    args: &GithubQueryArgs,
    github: &G,
) -> AgentResult<Value> {
    let action = args.action.trim();
    let limit = valid_limit(args.limit)?;
    match action {
        "search_repositories" => {
            let query = required_query(args.query.as_deref())?;
            let items = github
                .search_repositories(query, limit)
                .map_err(github_error)?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "search_issues" => {
            let query = required_query(args.query.as_deref())?;
            let include_prs = args.include_prs.unwrap_or(false);
            let items = github
                .search_issues(query, include_prs, limit)
                .map_err(github_error)?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "search_code" => {
            let query = required_query(args.query.as_deref())?;
            let items = github.search_code(query, limit).map_err(github_error)?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "list_issues" => {
            let repository = repository(args.repository.as_deref())?;
            let state = valid_state(args.state.as_deref(), &["open", "closed", "all"], "open")?;
            let search = clean_option(args.search.as_deref());
            let items = github
                .list_issues(&repository, &state, search, limit)
                .map_err(github_error)?;
            Ok(json!({"repository": repository.full_name(), "count": items.len(), "items": items}))
        }
        "view_issue" => {
            let repository = repository(args.repository.as_deref())?;
            let number = positive_number(args.number, "number")?;
            let issue = github
                .view_issue(&repository, number)
                .map_err(github_error)?;
            Ok(json!({"issue": issue}))
        }
        "list_pull_requests" => {
            let repository = repository(args.repository.as_deref())?;
            let state = valid_state(
                args.state.as_deref(),
                &["open", "closed", "merged", "all"],
                "open",
            )?;
            let search = clean_option(args.search.as_deref());
            let items = github
                .list_pull_requests(&repository, &state, search, limit)
                .map_err(github_error)?;
            Ok(json!({"repository": repository.full_name(), "count": items.len(), "items": items}))
        }
        "view_pull_request" => {
            let repository = repository(args.repository.as_deref())?;
            let number = positive_number(args.number, "number")?;
            let pull_request = github
                .view_pull_request(&repository, &number.to_string())
                .map_err(github_error)?;
            Ok(json!({"pull_request": pull_request}))
        }
        other => Err(invalid(&format!(
            "unknown action {other}; valid actions: search_repositories, search_issues, search_code, list_issues, view_issue, list_pull_requests, view_pull_request"
        ))),
    }
}

fn write_typed<G: GitHubOps + GitHubGenericOps>(
    ctx: &mut CompanyPermissionContext,
    args: &GithubWriteArgs,
    github: &G,
) -> AgentResult<Value> {
    let action = args.action.trim();
    let repository = repository(Some(args.repository.as_str()))?;
    let required_body = || -> AgentResult<&str> {
        args.body
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid("body must be a non-empty string"))
    };
    match action {
        "create_issue" => {
            let title = args
                .title
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| invalid("title must be a non-empty string"))?;
            let body = clean_option(args.body.as_deref()).unwrap_or("");
            let labels: Vec<String> = args
                .labels
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|label| label.trim().to_owned())
                .filter(|label| !label.is_empty())
                .collect();
            let created = github
                .create_issue(&repository, title, body, &labels)
                .map_err(github_error)?;
            audit(
                ctx,
                &format!("{}#{}", created.repository, created.number),
                "github.issue.create",
                &format!("title={title} labels={}", labels.join(",")),
            )?;
            Ok(json!({"issue": created}))
        }
        "comment_issue" => {
            let number = positive_number(args.number, "number")?;
            let body = required_body()?;
            let url = github
                .comment_issue(&repository, number, body)
                .map_err(github_error)?;
            audit(
                ctx,
                &format!("{}#{}", repository.full_name(), number),
                "github.issue.comment",
                &format!("body_chars={}", body.chars().count()),
            )?;
            Ok(json!({"url": url}))
        }
        "comment_pull_request" => {
            let number = positive_number(args.number, "number")?;
            let body = required_body()?;
            github
                .comment_pull_request(&repository, number, body)
                .map_err(github_error)?;
            audit(
                ctx,
                &format!("{}#{}", repository.full_name(), number),
                "github.pr.comment",
                &format!("body_chars={}", body.chars().count()),
            )?;
            Ok(json!({
                "status": "commented",
                "repository": repository.full_name(),
                "number": number
            }))
        }
        other => Err(invalid(&format!(
            "unknown action {other}; valid actions: create_issue, comment_issue, comment_pull_request"
        ))),
    }
}

fn required_query(value: Option<&str>) -> AgentResult<&str> {
    clean_option(value).ok_or_else(|| invalid("query must be a non-empty string"))
}

fn repository(raw: Option<&str>) -> AgentResult<GitHubRepo> {
    let raw = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("repository must be a non-empty string"))?;
    GitHubRepo::parse(raw).map_err(|error| invalid(&format!("invalid repository: {error}")))
}

fn clean_option(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn valid_state(value: Option<&str>, allowed: &[&str], default: &str) -> AgentResult<String> {
    let value = clean_option(value).unwrap_or(default).to_ascii_lowercase();
    if allowed.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(invalid(&format!(
            "state must be one of {}",
            allowed.join(", ")
        )))
    }
}

fn valid_limit(limit: Option<u32>) -> AgentResult<u32> {
    match limit {
        None => Ok(20),
        Some(value) if (1..=50).contains(&value) => Ok(value),
        Some(_) => Err(invalid("limit must be an integer from 1 to 50")),
    }
}

fn positive_number(number: Option<u64>, key: &str) -> AgentResult<u64> {
    number
        .filter(|number| *number > 0)
        .ok_or_else(|| invalid(&format!("{key} must be a positive integer")))
}

#[cfg(test)]
fn query_with<G: GitHubOps + GitHubGenericOps>(
    object: &serde_json::Map<String, Value>,
    github: &G,
) -> AgentResult<Value> {
    let args: GithubQueryArgs = serde_json::from_value(Value::Object(object.clone()))
        .map_err(|error| invalid(&format!("invalid arguments: {error}")))?;
    query_typed(&args, github)
}

#[cfg(test)]
fn write_with<G: GitHubOps + GitHubGenericOps>(
    ctx: &mut CompanyPermissionContext,
    object: &serde_json::Map<String, Value>,
    github: &G,
) -> AgentResult<Value> {
    let args: GithubWriteArgs = serde_json::from_value(Value::Object(object.clone()))
        .map_err(|error| invalid(&format!("invalid arguments: {error}")))?;
    write_typed(ctx, &args, github)
}

fn audit(
    ctx: &mut CompanyPermissionContext,
    target: &str,
    action: &str,
    detail: &str,
) -> AgentResult<()> {
    ctx.permissions
        .record_audit(
            &ctx.actor,
            target,
            action,
            Some(capabilities::GITHUB_WRITE),
            Some(detail),
        )
        .map_err(|error| tool_error(error.message))?;
    Ok(())
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.github: {message}"))
}

fn github_error(error: pg_github::GitHubError) -> AgentError {
    tool_error(error.to_string())
}

fn tool_error(message: String) -> AgentError {
    AgentError::ToolFailed {
        name: "company.github".into(),
        message,
    }
}

#[cfg(test)]
#[path = "github_tool_tests.rs"]
mod tests;
