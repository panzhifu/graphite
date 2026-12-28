//! Generic GitHub CLI tools: search repositories/issues/code, list/view issues
//! and PRs, create issues and post comments. All calls go through local `gh`.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_github::{GhCli, GitHubClient, GitHubGenericOps, GitHubOps, GitHubRepo};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const QUERY_NAME: &str = "company.github.query";
pub const WRITE_NAME: &str = "company.github.write";

pub struct GithubQueryTool;
pub struct GithubWriteTool;

impl Tool<CompanyPermissionContext> for GithubQueryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: QUERY_NAME.into(),
            description: "Read GitHub through the local gh CLI: search repositories/issues/code, list or view issues, list pull requests, or view one pull request. Requires company.github.read.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": [
                        "search_repositories",
                        "search_issues",
                        "search_code",
                        "list_issues",
                        "view_issue",
                        "list_pull_requests",
                        "view_pull_request"
                    ]},
                    "query": {"type": "string", "description": "GitHub search query, e.g. `repo:owner/project is:issue label:bug`."},
                    "repository": {"type": "string", "description": "Repository owner/name or GitHub URL."},
                    "number": {"type": "integer", "minimum": 1, "description": "Issue or pull request number."},
                    "state": {"type": "string", "description": "open|closed|all for issues; open|closed|merged|all for pull requests."},
                    "search": {"type": "string", "description": "Optional search filter for list_issues/list_pull_requests."},
                    "include_prs": {"type": "boolean", "description": "Include pull requests in search_issues."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum results, default 20."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            risk: ToolRisk::ReadOnly,
        }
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
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let _ = ctx;
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let client = GitHubClient::new(GhCli::new());
        let value = query_with(object, &client)?;
        serde_json::to_string(&value)
            .map_err(|error| invalid(&format!("serialize result: {error}")))
    }
}

impl Tool<CompanyPermissionContext> for GithubWriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: WRITE_NAME.into(),
            description: "Write to GitHub through the local gh CLI: create an issue, comment on an issue, or comment on a pull request. Requires company.github.write and user approval.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create_issue", "comment_issue", "comment_pull_request"]},
                    "repository": {"type": "string", "description": "Repository owner/name or GitHub URL."},
                    "number": {"type": "integer", "minimum": 1, "description": "Issue or pull request number."},
                    "title": {"type": "string", "description": "Issue title for create_issue."},
                    "body": {"type": "string", "description": "Issue body or comment text."},
                    "labels": {"type": "array", "items": {"type": "string"}, "description": "Optional issue labels for create_issue."}
                },
                "required": ["action", "repository"],
                "additionalProperties": false
            }),
            risk: ToolRisk::Network,
        }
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
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let client = GitHubClient::new(GhCli::new());
        let value = write_with(ctx, object, &client)?;
        serde_json::to_string(&value)
            .map_err(|error| invalid(&format!("serialize result: {error}")))
    }
}

fn query_with<G: GitHubOps + GitHubGenericOps>(
    object: &Map<String, Value>,
    github: &G,
) -> AgentResult<Value> {
    let action = required_str(object, "action")?;
    match action {
        "search_repositories" => {
            check_keys(object, &["action", "query", "limit"])?;
            let query = required_str(object, "query")?;
            let limit = limit(object)?;
            let items = github
                .search_repositories(query, limit)
                .map_err(github_error)?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "search_issues" => {
            check_keys(object, &["action", "query", "include_prs", "limit"])?;
            let query = required_str(object, "query")?;
            let include_prs = optional_bool(object, "include_prs")?.unwrap_or(false);
            let limit = limit(object)?;
            let items = github
                .search_issues(query, include_prs, limit)
                .map_err(github_error)?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "search_code" => {
            check_keys(object, &["action", "query", "limit"])?;
            let query = required_str(object, "query")?;
            let limit = limit(object)?;
            let items = github.search_code(query, limit).map_err(github_error)?;
            Ok(json!({"count": items.len(), "items": items}))
        }
        "list_issues" => {
            check_keys(
                object,
                &["action", "repository", "state", "search", "limit"],
            )?;
            let repository = repository(object)?;
            let state = state(object, &["open", "closed", "all"], "open")?;
            let search = optional_str(object, "search")?;
            let limit = limit(object)?;
            let items = github
                .list_issues(&repository, &state, search.as_deref(), limit)
                .map_err(github_error)?;
            Ok(json!({"repository": repository.full_name(), "count": items.len(), "items": items}))
        }
        "view_issue" => {
            check_keys(object, &["action", "repository", "number"])?;
            let repository = repository(object)?;
            let number = positive_number(object, "number")?;
            let issue = github
                .view_issue(&repository, number)
                .map_err(github_error)?;
            Ok(json!({"issue": issue}))
        }
        "list_pull_requests" => {
            check_keys(
                object,
                &["action", "repository", "state", "search", "limit"],
            )?;
            let repository = repository(object)?;
            let state = state(object, &["open", "closed", "merged", "all"], "open")?;
            let search = optional_str(object, "search")?;
            let limit = limit(object)?;
            let items = github
                .list_pull_requests(&repository, &state, search.as_deref(), limit)
                .map_err(github_error)?;
            Ok(json!({"repository": repository.full_name(), "count": items.len(), "items": items}))
        }
        "view_pull_request" => {
            check_keys(object, &["action", "repository", "number"])?;
            let repository = repository(object)?;
            let number = positive_number(object, "number")?;
            let pull_request = github
                .view_pull_request(&repository, &number.to_string())
                .map_err(github_error)?;
            Ok(json!({"pull_request": pull_request}))
        }
        other => Err(invalid(&format!("unknown action {other}"))),
    }
}

fn write_with<G: GitHubOps + GitHubGenericOps>(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
    github: &G,
) -> AgentResult<Value> {
    let action = required_str(object, "action")?;
    match action {
        "create_issue" => {
            check_keys(object, &["action", "repository", "title", "body", "labels"])?;
            let repository = repository(object)?;
            let title = required_str(object, "title")?;
            let body = optional_str(object, "body")?.unwrap_or_default();
            let labels = optional_string_list(object, "labels")?;
            let created = github
                .create_issue(&repository, title, &body, &labels)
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
            check_keys(object, &["action", "repository", "number", "body"])?;
            let repository = repository(object)?;
            let number = positive_number(object, "number")?;
            let body = required_str(object, "body")?;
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
            check_keys(object, &["action", "repository", "number", "body"])?;
            let repository = repository(object)?;
            let number = positive_number(object, "number")?;
            let body = required_str(object, "body")?;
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
        other => Err(invalid(&format!("unknown action {other}"))),
    }
}

fn repository(object: &Map<String, Value>) -> AgentResult<GitHubRepo> {
    let raw = required_str(object, "repository")?;
    GitHubRepo::parse(raw).map_err(|error| invalid(&format!("invalid repository: {error}")))
}

fn state(object: &Map<String, Value>, allowed: &[&str], default: &str) -> AgentResult<String> {
    let value = optional_str(object, "state")?.unwrap_or_else(|| default.to_owned());
    let value = value.to_ascii_lowercase();
    if allowed.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(invalid(&format!(
            "state must be one of {}",
            allowed.join(", ")
        )))
    }
}

fn limit(object: &Map<String, Value>) -> AgentResult<u32> {
    match object.get("limit") {
        None | Some(Value::Null) => Ok(20),
        Some(value) => value
            .as_u64()
            .filter(|limit| (1..=50).contains(limit))
            .map(|limit| limit as u32)
            .ok_or_else(|| invalid("limit must be an integer from 1 to 50")),
    }
}

fn positive_number(object: &Map<String, Value>, key: &str) -> AgentResult<u64> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .filter(|number| *number > 0)
        .ok_or_else(|| invalid(&format!("{key} must be a positive integer")))
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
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

fn optional_string_list(object: &Map<String, Value>, key: &str) -> AgentResult<Vec<String>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(value) if !value.trim().is_empty() => Ok(value.trim().to_owned()),
                _ => Err(invalid(&format!("{key} entries must be non-empty strings"))),
            })
            .collect(),
        Some(_) => Err(invalid(&format!("{key} must be an array of strings"))),
    }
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
