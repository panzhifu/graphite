//! GitHub repository, pull request and check data shapes.
//!
//! All JSON parsing lives here so the CLI layer only owns subprocess calls and
//! the company workbench can depend on one stable normalized snapshot type.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::GitHubError;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GitHubRepo {
    owner: String,
    name: String,
}

impl GitHubRepo {
    pub fn new(owner: impl Into<String>, name: impl Into<String>) -> Result<Self, GitHubError> {
        let owner = owner.into().trim().to_owned();
        let name = name.into().trim().to_owned();
        validate_segment(&owner, "owner")?;
        validate_segment(&name, "name")?;
        Ok(Self { owner, name })
    }

    /// Parse `owner/name`, HTTPS/HTTP, SSH or `git@github.com:` repository URLs.
    pub fn parse(input: &str) -> Result<Self, GitHubError> {
        let raw = input.trim().trim_end_matches('/');
        if raw.is_empty() {
            return Err(invalid_repo("repository must not be empty"));
        }
        let path = if let Some(rest) = raw.strip_prefix("git@github.com:") {
            rest.to_owned()
        } else if let Some(rest) = raw.strip_prefix("ssh://git@github.com/") {
            rest.to_owned()
        } else if let Some(rest) = raw
            .strip_prefix("https://github.com/")
            .or_else(|| raw.strip_prefix("http://github.com/"))
        {
            rest.to_owned()
        } else if !raw.contains("://") && !raw.starts_with("git@") && raw.matches('/').count() == 1
        {
            raw.to_owned()
        } else {
            return Err(invalid_repo(input));
        };
        let path = path.split(['?', '#']).next().unwrap_or("");
        let path = path.strip_suffix(".git").unwrap_or(path);
        let mut parts = path.split('/');
        let owner = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        if parts.next().is_some() {
            return Err(invalid_repo(input));
        }
        Self::new(owner, name).map_err(|_| invalid_repo(input))
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn clone_url(&self) -> String {
        format!("https://github.com/{}.git", self.full_name())
    }

    pub fn web_url(&self) -> String {
        format!("https://github.com/{}", self.full_name())
    }
}

impl fmt::Display for GitHubRepo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

fn invalid_repo(input: impl fmt::Display) -> GitHubError {
    GitHubError::InvalidRepository(input.to_string())
}

fn validate_segment(segment: &str, label: &str) -> Result<(), GitHubError> {
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
    {
        return Err(invalid_repo(format!(
            "invalid repository {label}: {segment}"
        )));
    }
    Ok(())
}

/// Parse a pull request number, `#number` or GitHub pull request URL.
pub fn parse_pull_request_reference(
    input: &str,
    default_repo: &GitHubRepo,
) -> Result<(GitHubRepo, String), GitHubError> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(invalid_reference(
            "pull request reference must not be empty",
        ));
    }
    if let Some(position) = raw.find("/pull/") {
        let repo_part = raw[..position]
            .trim_end_matches('/')
            .rsplit("github.com/")
            .next()
            .unwrap_or(&raw[..position]);
        let repo = GitHubRepo::parse(repo_part)?;
        let number = raw[position + "/pull/".len()..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .parse::<u64>()
            .map_err(|_| invalid_reference(raw))?;
        if number == 0 {
            return Err(invalid_reference(raw));
        }
        return Ok((repo, number.to_string()));
    }
    let digits = raw.strip_prefix('#').unwrap_or(raw);
    let number = digits.parse::<u64>().map_err(|_| invalid_reference(raw))?;
    if number == 0 {
        return Err(invalid_reference(raw));
    }
    Ok((default_repo.clone(), number.to_string()))
}

fn invalid_reference(input: impl fmt::Display) -> GitHubError {
    GitHubError::InvalidReference(input.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
}

impl PullRequestState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    fn parse_gh(value: &str) -> Option<Self> {
        match value.trim().to_ascii_uppercase().as_str() {
            "OPEN" => Some(Self::Open),
            "MERGED" => Some(Self::Merged),
            "CLOSED" => Some(Self::Closed),
            _ => None,
        }
    }
}

impl fmt::Display for PullRequestState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::Merge => "--merge",
            Self::Squash => "--squash",
            Self::Rebase => "--rebase",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewAction {
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::Approve => "--approve",
            Self::RequestChanges => "--request-changes",
            Self::Comment => "--comment",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CheckSummary {
    pub total: u32,
    pub passing: u32,
    pub failing: u32,
    pub pending: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub repository: GitHubRepo,
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: PullRequestState,
    pub draft: bool,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub head_repository: Option<GitHubRepo>,
    pub merge_commit: Option<String>,
    pub merged_at: Option<String>,
    pub mergeable: Option<String>,
    pub review_decision: Option<String>,
    pub checks: CheckSummary,
    pub commit_count: u32,
    pub updated_at: Option<String>,
}

impl PullRequest {
    pub fn is_open(&self) -> bool {
        self.state == PullRequestState::Open
    }

    pub fn is_merged(&self) -> bool {
        self.state == PullRequestState::Merged
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePullRequestRequest {
    pub repository: GitHubRepo,
    pub head_repository: GitHubRepo,
    pub head_ref: String,
    pub base_ref: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

pub const PR_VIEW_FIELDS: &str = "number,url,title,state,isDraft,headRefName,baseRefName,headRefOid,headRepository,mergeCommit,mergedAt,mergeable,reviewDecision,statusCheckRollup,commits,updatedAt";

pub fn parse_pull_request_json(
    repository: &GitHubRepo,
    text: &str,
) -> Result<PullRequest, GitHubError> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        GitHubError::InvalidResponse(format!("invalid pull request JSON: {error}"))
    })?;
    parse_pull_request_value(repository, &value)
}

fn parse_pull_request_value(
    repository: &GitHubRepo,
    value: &Value,
) -> Result<PullRequest, GitHubError> {
    let number = value
        .get("number")
        .and_then(Value::as_u64)
        .filter(|number| *number > 0)
        .ok_or_else(|| GitHubError::InvalidResponse("missing pull request number".into()))?;
    let url = required_string(value, "url")?;
    let state_raw = required_string(value, "state")?;
    let state = PullRequestState::parse_gh(&state_raw).ok_or_else(|| {
        GitHubError::InvalidResponse(format!("unknown pull request state: {state_raw}"))
    })?;
    let head_repository = value.get("headRepository").and_then(parse_repo_value);
    let checks = parse_checks(value.get("statusCheckRollup"));
    let commit_count = value
        .get("commits")
        .and_then(Value::as_array)
        .map(|commits| commits.len() as u32)
        .unwrap_or(0);
    Ok(PullRequest {
        repository: repository.clone(),
        number,
        url,
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        state,
        draft: value
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        head_ref: text_value(value, "headRefName"),
        base_ref: text_value(value, "baseRefName"),
        head_sha: text_value(value, "headRefOid"),
        head_repository,
        merge_commit: value.get("mergeCommit").and_then(parse_commit_oid),
        merged_at: optional_string(value, "mergedAt"),
        mergeable: optional_string(value, "mergeable"),
        review_decision: optional_string(value, "reviewDecision"),
        checks,
        commit_count,
        updated_at: optional_string(value, "updatedAt"),
    })
}

fn required_string(value: &Value, key: &str) -> Result<String, GitHubError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| GitHubError::InvalidResponse(format!("missing pull request field: {key}")))
}

fn text_value(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn optional_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_repo_value(value: &Value) -> Option<GitHubRepo> {
    if let Some(full) = value
        .get("nameWithOwner")
        .and_then(Value::as_str)
        .or_else(|| value.get("full_name").and_then(Value::as_str))
        && let Ok(repo) = GitHubRepo::parse(full)
    {
        return Some(repo);
    }
    let name = value.get("name").and_then(Value::as_str)?;
    let owner = value
        .get("owner")
        .and_then(|owner| owner.get("login").and_then(Value::as_str))
        .or_else(|| value.get("owner").and_then(Value::as_str))?;
    GitHubRepo::new(owner, name).ok()
}

fn parse_commit_oid(value: &Value) -> Option<String> {
    match value {
        Value::String(oid) if !oid.trim().is_empty() => Some(oid.trim().to_owned()),
        Value::Object(map) => map
            .get("oid")
            .and_then(Value::as_str)
            .filter(|oid| !oid.trim().is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

fn parse_checks(value: Option<&Value>) -> CheckSummary {
    let mut summary = CheckSummary::default();
    let Some(entries) = value.and_then(Value::as_array) else {
        return summary;
    };
    for entry in entries {
        summary.total = summary.total.saturating_add(1);
        let status = entry.get("status").and_then(Value::as_str);
        let conclusion = entry.get("conclusion").and_then(Value::as_str);
        let state = entry.get("state").and_then(Value::as_str);
        let outcome = if let Some(status) = status {
            if status.eq_ignore_ascii_case("COMPLETED") {
                match conclusion
                    .map(|value| value.to_ascii_uppercase())
                    .as_deref()
                {
                    Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => 1,
                    Some(_) => 2,
                    None => 0,
                }
            } else {
                0
            }
        } else if let Some(state) = state {
            match state.to_ascii_uppercase().as_str() {
                "SUCCESS" => 1,
                "FAILURE" | "ERROR" => 2,
                _ => 0,
            }
        } else {
            0
        };
        match outcome {
            1 => summary.passing = summary.passing.saturating_add(1),
            2 => summary.failing = summary.failing.saturating_add(1),
            _ => summary.pending = summary.pending.saturating_add(1),
        }
    }
    summary
}

/// Extract a pull request URL from `gh pr create` stdout and return its number.
pub fn parse_created_pull_request(stdout: &str) -> Result<(String, u64), GitHubError> {
    for line in stdout.lines() {
        let line = line.trim();
        if let Some(start) = line.find("https://") {
            let url = line[start..].split_whitespace().next().unwrap_or("");
            if let Some(position) = url.find("/pull/") {
                let number = url[position + "/pull/".len()..]
                    .split(['/', '?', '#'])
                    .next()
                    .unwrap_or("")
                    .parse::<u64>()
                    .map_err(|_| {
                        GitHubError::InvalidResponse(format!("invalid created PR URL: {url}"))
                    })?;
                return Ok((url.to_owned(), number));
            }
        }
    }
    Err(GitHubError::InvalidResponse(format!(
        "gh pr create did not return a pull request URL: {}",
        stdout.trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repository_shapes() {
        for input in [
            "owner/repo",
            "https://github.com/owner/repo",
            "https://github.com/owner/repo/",
            "https://github.com/owner/repo.git",
            "git@github.com:owner/repo.git",
            "ssh://git@github.com/owner/repo.git",
        ] {
            let repo = GitHubRepo::parse(input).unwrap();
            assert_eq!(repo.owner(), "owner");
            assert_eq!(repo.name(), "repo");
            assert_eq!(repo.full_name(), "owner/repo");
        }
        for input in [
            "",
            "owner",
            "owner/repo/extra",
            "https://gitlab.com/owner/repo",
            "owner/repo with space",
            "https://github.com/owner/repo/pull/1",
        ] {
            assert!(GitHubRepo::parse(input).is_err(), "{input}");
        }
    }

    #[test]
    fn parses_pull_request_references() {
        let fallback = GitHubRepo::parse("owner/repo").unwrap();
        let (repo, number) =
            parse_pull_request_reference("https://github.com/other/project/pull/42", &fallback)
                .unwrap();
        assert_eq!(repo.full_name(), "other/project");
        assert_eq!(number, "42");
        let (repo, number) = parse_pull_request_reference("#7", &fallback).unwrap();
        assert_eq!(repo, fallback);
        assert_eq!(number, "7");
        let (_, number) = parse_pull_request_reference("12", &fallback).unwrap();
        assert_eq!(number, "12");
        assert!(parse_pull_request_reference("feature-branch", &fallback).is_err());
        assert!(parse_pull_request_reference("0", &fallback).is_err());
    }

    #[test]
    fn parses_pull_request_json_with_checks_and_fork_metadata() {
        let base = GitHubRepo::parse("upstream/project").unwrap();
        let json = r#"{
            "number": 12,
            "url": "https://github.com/upstream/project/pull/12",
            "title": "Add GitHub PR integration",
            "state": "OPEN",
            "isDraft": true,
            "headRefName": "company/task-abc",
            "baseRefName": "main",
            "headRefOid": "abc123",
            "headRepository": {"name": "project", "owner": {"login": "me"}},
            "mergeCommit": null,
            "mergedAt": null,
            "mergeable": "MERGEABLE",
            "reviewDecision": "REVIEW_REQUIRED",
            "statusCheckRollup": [
                {"status": "COMPLETED", "conclusion": "SUCCESS"},
                {"status": "COMPLETED", "conclusion": "FAILURE"},
                {"status": "IN_PROGRESS", "conclusion": null},
                {"state": "PENDING"}
            ],
            "commits": [{"oid": "a"}, {"oid": "b"}, {"oid": "c"}],
            "updatedAt": "2026-12-28T10:00:00Z"
        }"#;
        let pr = parse_pull_request_json(&base, json).unwrap();
        assert_eq!(pr.repository, base);
        assert_eq!(pr.number, 12);
        assert_eq!(pr.state, PullRequestState::Open);
        assert!(pr.draft);
        assert_eq!(pr.head_ref, "company/task-abc");
        assert_eq!(pr.base_ref, "main");
        assert_eq!(pr.head_sha, "abc123");
        assert_eq!(pr.head_repository.unwrap().full_name(), "me/project");
        assert_eq!(pr.merge_commit, None);
        assert_eq!(pr.review_decision.as_deref(), Some("REVIEW_REQUIRED"));
        assert_eq!(pr.commit_count, 3);
        assert_eq!(
            pr.checks,
            CheckSummary {
                total: 4,
                passing: 1,
                failing: 1,
                pending: 2,
            }
        );
    }

    #[test]
    fn parses_merged_pull_request_merge_commit() {
        let base = GitHubRepo::parse("owner/repo").unwrap();
        let json = r#"{
            "number": 3,
            "url": "https://github.com/owner/repo/pull/3",
            "title": "Merged",
            "state": "MERGED",
            "isDraft": false,
            "headRefName": "feature",
            "baseRefName": "main",
            "headRefOid": "head",
            "mergeCommit": {"oid": "merge123"},
            "mergedAt": "2026-12-28T11:00:00Z",
            "statusCheckRollup": []
        }"#;
        let pr = parse_pull_request_json(&base, json).unwrap();
        assert_eq!(pr.state, PullRequestState::Merged);
        assert_eq!(pr.merge_commit.as_deref(), Some("merge123"));
        assert!(pr.is_merged());
    }

    #[test]
    fn parses_created_pull_request_url() {
        let (url, number) =
            parse_created_pull_request("https://github.com/owner/repo/pull/99\n").unwrap();
        assert_eq!(url, "https://github.com/owner/repo/pull/99");
        assert_eq!(number, 99);
        assert!(parse_created_pull_request("no url here").is_err());
    }
}
