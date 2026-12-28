//! Generic GitHub CLI data shapes: repository/issue/code search, issue
//! list/view/create/comment and pull request list summaries.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::GitHubError;
use crate::model::GitHubRepo;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoSearchItem {
    pub full_name: String,
    pub description: Option<String>,
    pub url: String,
    pub private: bool,
    pub fork: bool,
    pub archived: bool,
    pub stars: u64,
    pub language: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSummary {
    pub repository: Option<String>,
    pub number: u64,
    pub title: String,
    pub state: String,
    pub url: String,
    pub author: Option<String>,
    pub labels: Vec<String>,
    pub comments: u32,
    pub is_pull_request: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    pub author: Option<String>,
    pub body: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueDetail {
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub state: String,
    pub body: String,
    pub url: String,
    pub author: Option<String>,
    pub labels: Vec<String>,
    pub comments: Vec<IssueComment>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSearchItem {
    pub repository: Option<String>,
    pub path: String,
    pub url: String,
    pub sha: Option<String>,
    pub text_matches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestListItem {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub url: String,
    pub author: Option<String>,
    pub head_ref: String,
    pub base_ref: String,
    pub draft: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueCreated {
    pub repository: String,
    pub number: u64,
    pub url: String,
}

impl fmt::Display for IssueCreated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{} ({})", self.repository, self.number, self.url)
    }
}

pub const REPO_SEARCH_FIELDS: &str =
    "fullName,description,url,isPrivate,isFork,isArchived,stargazersCount,language,updatedAt";
pub const ISSUE_SEARCH_FIELDS: &str = "repository,number,title,state,url,author,labels,commentsCount,isPullRequest,createdAt,updatedAt";
pub const CODE_SEARCH_FIELDS: &str = "path,repository,sha,textMatches,url";
pub const ISSUE_LIST_FIELDS: &str =
    "number,title,state,url,author,labels,comments,createdAt,updatedAt";
pub const ISSUE_VIEW_FIELDS: &str =
    "number,title,state,body,url,author,labels,comments,createdAt,updatedAt";
pub const PR_LIST_FIELDS: &str =
    "number,title,state,url,author,headRefName,baseRefName,isDraft,createdAt,updatedAt";

fn invalid_response(message: impl Into<String>) -> GitHubError {
    GitHubError::InvalidResponse(message.into())
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn author(value: &Value) -> Option<String> {
    match value.get("author") {
        Some(Value::String(login)) if !login.trim().is_empty() => Some(login.trim().to_owned()),
        Some(Value::Object(_)) => string_field(value.get("author").unwrap(), "login"),
        _ => string_field(value, "author"),
    }
}

fn labels(value: &Value) -> Vec<String> {
    value
        .get("labels")
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(|label| match label {
                    Value::String(name) => {
                        Some(name.trim().to_owned()).filter(|name| !name.is_empty())
                    }
                    Value::Object(_) => string_field(label, "name"),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn repository_name(value: &Value) -> Option<String> {
    match value.get("repository") {
        Some(Value::String(name)) if !name.trim().is_empty() => Some(name.trim().to_owned()),
        Some(Value::Object(repo)) => repo
            .get("nameWithOwner")
            .and_then(Value::as_str)
            .or_else(|| repo.get("full_name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        _ => string_field(value, "repository"),
    }
}

fn count(value: &Value, array_key: &str, count_key: &str) -> u32 {
    if let Some(count) = value.get(count_key).and_then(Value::as_u64) {
        return count.min(u64::from(u32::MAX)) as u32;
    }
    value
        .get(array_key)
        .and_then(Value::as_array)
        .map_or(0, |items| items.len() as u32)
}

pub fn parse_repo_search(text: &str) -> Result<Vec<RepoSearchItem>, GitHubError> {
    let values: Value = serde_json::from_str(text)
        .map_err(|error| invalid_response(format!("invalid repository search JSON: {error}")))?;
    let items = values
        .as_array()
        .ok_or_else(|| invalid_response("repository search response is not an array"))?;
    items
        .iter()
        .map(|item| {
            let full_name = string_field(item, "fullName")
                .ok_or_else(|| invalid_response("repository search item has no fullName"))?;
            let url = string_field(item, "url")
                .ok_or_else(|| invalid_response("repository search item has no url"))?;
            Ok(RepoSearchItem {
                full_name,
                description: string_field(item, "description"),
                url,
                private: item
                    .get("isPrivate")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                fork: item.get("isFork").and_then(Value::as_bool).unwrap_or(false),
                archived: item
                    .get("isArchived")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                stars: item
                    .get("stargazersCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                language: string_field(item, "language"),
                updated_at: string_field(item, "updatedAt"),
            })
        })
        .collect()
}

pub fn parse_issue_search(text: &str) -> Result<Vec<IssueSummary>, GitHubError> {
    let values: Value = serde_json::from_str(text)
        .map_err(|error| invalid_response(format!("invalid issue search JSON: {error}")))?;
    parse_issue_summaries(&values, None)
}

pub fn parse_issue_list(
    text: &str,
    repository: &GitHubRepo,
) -> Result<Vec<IssueSummary>, GitHubError> {
    let values: Value = serde_json::from_str(text)
        .map_err(|error| invalid_response(format!("invalid issue list JSON: {error}")))?;
    parse_issue_summaries(&values, Some(repository.full_name()))
}

fn parse_issue_summaries(
    values: &Value,
    default_repository: Option<String>,
) -> Result<Vec<IssueSummary>, GitHubError> {
    let items = values
        .as_array()
        .ok_or_else(|| invalid_response("issue response is not an array"))?;
    items
        .iter()
        .map(|item| {
            let number = item
                .get("number")
                .and_then(Value::as_u64)
                .filter(|number| *number > 0)
                .ok_or_else(|| invalid_response("issue item has no number"))?;
            let title = string_field(item, "title").unwrap_or_default();
            let url = string_field(item, "url")
                .ok_or_else(|| invalid_response("issue item has no url"))?;
            Ok(IssueSummary {
                repository: repository_name(item).or_else(|| default_repository.clone()),
                number,
                title,
                state: string_field(item, "state").unwrap_or_default(),
                url,
                author: author(item),
                labels: labels(item),
                comments: count(item, "comments", "commentsCount"),
                is_pull_request: item
                    .get("isPullRequest")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                created_at: string_field(item, "createdAt"),
                updated_at: string_field(item, "updatedAt"),
            })
        })
        .collect()
}

pub fn parse_issue_view(repository: &GitHubRepo, text: &str) -> Result<IssueDetail, GitHubError> {
    let item: Value = serde_json::from_str(text)
        .map_err(|error| invalid_response(format!("invalid issue JSON: {error}")))?;
    let number = item
        .get("number")
        .and_then(Value::as_u64)
        .filter(|number| *number > 0)
        .ok_or_else(|| invalid_response("issue has no number"))?;
    let url = string_field(&item, "url").ok_or_else(|| invalid_response("issue has no url"))?;
    let comments = item
        .get("comments")
        .and_then(Value::as_array)
        .map(|comments| {
            comments
                .iter()
                .filter_map(|comment| {
                    let body = string_field(comment, "body")?;
                    Some(IssueComment {
                        author: author(comment),
                        body,
                        created_at: string_field(comment, "createdAt"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(IssueDetail {
        repository: repository.full_name(),
        number,
        title: string_field(&item, "title").unwrap_or_default(),
        state: string_field(&item, "state").unwrap_or_default(),
        body: string_field(&item, "body").unwrap_or_default(),
        url,
        author: author(&item),
        labels: labels(&item),
        comments,
        created_at: string_field(&item, "createdAt"),
        updated_at: string_field(&item, "updatedAt"),
    })
}

pub fn parse_code_search(text: &str) -> Result<Vec<CodeSearchItem>, GitHubError> {
    let values: Value = serde_json::from_str(text)
        .map_err(|error| invalid_response(format!("invalid code search JSON: {error}")))?;
    let items = values
        .as_array()
        .ok_or_else(|| invalid_response("code search response is not an array"))?;
    items
        .iter()
        .map(|item| {
            let path = string_field(item, "path")
                .ok_or_else(|| invalid_response("code search item has no path"))?;
            let mut matches = Vec::new();
            let mut fallback_url = None;
            if let Some(entries) = item.get("textMatches").and_then(Value::as_array) {
                for entry in entries {
                    if fallback_url.is_none() {
                        fallback_url = string_field(entry, "url");
                    }
                    if let Some(fragment) = string_field(entry, "fragment") {
                        matches.push(fragment);
                    }
                }
            }
            let url = string_field(item, "url")
                .or(fallback_url)
                .ok_or_else(|| invalid_response("code search item has no url"))?;
            Ok(CodeSearchItem {
                repository: repository_name(item),
                path,
                url,
                sha: string_field(item, "sha"),
                text_matches: matches,
            })
        })
        .collect()
}

pub fn parse_pr_list(text: &str) -> Result<Vec<PullRequestListItem>, GitHubError> {
    let values: Value = serde_json::from_str(text)
        .map_err(|error| invalid_response(format!("invalid pull request list JSON: {error}")))?;
    let items = values
        .as_array()
        .ok_or_else(|| invalid_response("pull request list response is not an array"))?;
    items
        .iter()
        .map(|item| {
            let number = item
                .get("number")
                .and_then(Value::as_u64)
                .filter(|number| *number > 0)
                .ok_or_else(|| invalid_response("pull request item has no number"))?;
            let url = string_field(item, "url")
                .ok_or_else(|| invalid_response("pull request item has no url"))?;
            Ok(PullRequestListItem {
                number,
                title: string_field(item, "title").unwrap_or_default(),
                state: string_field(item, "state").unwrap_or_default(),
                url,
                author: author(item),
                head_ref: string_field(item, "headRefName").unwrap_or_default(),
                base_ref: string_field(item, "baseRefName").unwrap_or_default(),
                draft: item
                    .get("isDraft")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                created_at: string_field(item, "createdAt"),
                updated_at: string_field(item, "updatedAt"),
            })
        })
        .collect()
}

/// Parse the URL printed by `gh issue create` into repository and number.
pub fn parse_created_issue(stdout: &str) -> Result<IssueCreated, GitHubError> {
    for line in stdout.lines() {
        let line = line.trim();
        let Some(start) = line.find("https://github.com/") else {
            continue;
        };
        let url = line[start..].split_whitespace().next().unwrap_or("");
        let Some(position) = url.find("/issues/") else {
            continue;
        };
        let repo_part = &url["https://github.com/".len()..position];
        let repository = GitHubRepo::parse(repo_part)?;
        let number = url[position + "/issues/".len()..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .parse::<u64>()
            .map_err(|_| invalid_response(format!("invalid created issue URL: {url}")))?;
        if number == 0 {
            return Err(invalid_response(format!(
                "invalid created issue URL: {url}"
            )));
        }
        return Ok(IssueCreated {
            repository: repository.full_name(),
            number,
            url: url.to_owned(),
        });
    }
    Err(invalid_response(format!(
        "gh issue create did not return an issue URL: {}",
        stdout.trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repository_and_code_search_json() {
        let repos = parse_repo_search(
            r#"[{"fullName":"owner/repo","description":"Demo","url":"https://github.com/owner/repo","isPrivate":false,"isFork":true,"isArchived":false,"stargazersCount":12,"language":"Rust","updatedAt":"2026-12-28T00:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(repos[0].full_name, "owner/repo");
        assert_eq!(repos[0].stars, 12);
        assert!(repos[0].fork);

        let code = parse_code_search(
            r#"[{"path":"src/main.rs","repository":{"nameWithOwner":"owner/repo"},"sha":"abc","url":"https://github.com/owner/repo/blob/abc/src/main.rs","textMatches":[{"fragment":"fn main() {}"}]}]"#,
        )
        .unwrap();
        assert_eq!(code[0].path, "src/main.rs");
        assert_eq!(code[0].repository.as_deref(), Some("owner/repo"));
        assert_eq!(code[0].text_matches, vec!["fn main() {}"]);
    }

    #[test]
    fn parses_issue_search_list_and_view() {
        let search = parse_issue_search(
            r#"[{"repository":{"nameWithOwner":"cli/cli"},"number":7,"title":"Bug","state":"open","url":"https://github.com/cli/cli/issues/7","author":{"login":"me"},"labels":[{"name":"bug"}],"commentsCount":2,"isPullRequest":false,"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-02T00:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(search[0].repository.as_deref(), Some("cli/cli"));
        assert_eq!(search[0].comments, 2);
        assert_eq!(search[0].labels, vec!["bug"]);

        let repo = GitHubRepo::parse("owner/repo").unwrap();
        let list = parse_issue_list(
            r#"[{"number":9,"title":"Issue","state":"OPEN","url":"https://github.com/owner/repo/issues/9","author":{"login":"dev"},"labels":["feature"],"comments":[],"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-02T00:00:00Z"}]"#,
            &repo,
        )
        .unwrap();
        assert_eq!(list[0].repository.as_deref(), Some("owner/repo"));
        assert_eq!(list[0].author.as_deref(), Some("dev"));

        let detail = parse_issue_view(
            &repo,
            r#"{"number":9,"title":"Issue","state":"OPEN","body":"body","url":"https://github.com/owner/repo/issues/9","author":{"login":"dev"},"labels":[{"name":"bug"}],"comments":[{"author":{"login":"a"},"body":"ok","createdAt":"2026-01-03T00:00:00Z"}],"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-02T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(detail.comments.len(), 1);
        assert_eq!(detail.comments[0].body, "ok");
    }

    #[test]
    fn parses_pr_list_and_created_issue_url() {
        let prs = parse_pr_list(
            r#"[{"number":3,"title":"PR","state":"MERGED","url":"https://github.com/owner/repo/pull/3","author":{"login":"a"},"headRefName":"feature","baseRefName":"main","isDraft":false,"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-02T00:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(prs[0].head_ref, "feature");
        let created = parse_created_issue("https://github.com/owner/repo/issues/42\n").unwrap();
        assert_eq!(created.repository, "owner/repo");
        assert_eq!(created.number, 42);
    }
}
