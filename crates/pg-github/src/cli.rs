//! GitHub CLI (`gh`) backend for pull request and repository operations.
//!
//! Authentication stays in the user's `gh` configuration; Graphite never reads
//! or stores tokens. Tests inject a [`GhRunner`] instead of spawning `gh`.

use std::path::Path;
use std::process::Command;

use crate::GitHubError;
use crate::model::{
    CreatePullRequestRequest, GitHubRepo, MergeMethod, PR_VIEW_FIELDS, PullRequest, ReviewAction,
    parse_created_pull_request, parse_pull_request_json,
};

pub trait GhRunner: Send + Sync {
    fn run(&self, args: &[String]) -> Result<String, GitHubError>;
}

#[derive(Debug, Clone)]
pub struct GhCli {
    program: String,
}

impl Default for GhCli {
    fn default() -> Self {
        Self::new()
    }
}

impl GhCli {
    pub fn new() -> Self {
        Self {
            program: "gh".to_owned(),
        }
    }

    pub fn with_program(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
        }
    }

    pub fn program(&self) -> &str {
        &self.program
    }
}

impl GhRunner for GhCli {
    fn run(&self, args: &[String]) -> Result<String, GitHubError> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = command.output().map_err(|error| {
            GitHubError::Io(format!(
                "无法执行 GitHub CLI ({}): {error}；请先安装 gh 并运行 gh auth login",
                self.program
            ))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let message = if !stderr.is_empty() { stderr } else { stdout };
            return Err(GitHubError::Command {
                command: format!("gh {}", args.join(" ")),
                message,
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Low-level GitHub operations used by the company workbench flow.
pub trait GitHubOps {
    fn view_pull_request(
        &self,
        repository: &GitHubRepo,
        reference: &str,
    ) -> Result<PullRequest, GitHubError>;

    fn create_pull_request(
        &self,
        request: &CreatePullRequestRequest,
    ) -> Result<PullRequest, GitHubError>;

    fn merge_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        method: MergeMethod,
    ) -> Result<(), GitHubError>;

    fn review_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        action: ReviewAction,
        body: Option<&str>,
    ) -> Result<(), GitHubError>;

    fn comment_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        body: &str,
    ) -> Result<(), GitHubError>;

    fn close_pull_request(&self, repository: &GitHubRepo, number: u64) -> Result<(), GitHubError>;

    fn fork_repository(&self, repository: &GitHubRepo) -> Result<GitHubRepo, GitHubError>;

    fn clone_repository(&self, repository: &GitHubRepo, path: &Path) -> Result<(), GitHubError>;
}

#[derive(Debug, Clone)]
pub struct GitHubClient<R> {
    runner: R,
}

impl<R> GitHubClient<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    pub fn runner(&self) -> &R {
        &self.runner
    }
}

pub type GhClient = GitHubClient<GhCli>;

impl<R: GhRunner> GitHubClient<R> {
    pub(crate) fn run(&self, args: Vec<String>) -> Result<String, GitHubError> {
        self.runner.run(&args)
    }

    fn view_args(repository: &GitHubRepo, reference: &str) -> Vec<String> {
        vec![
            "pr".into(),
            "view".into(),
            reference.to_owned(),
            "--repo".into(),
            repository.full_name(),
            "--json".into(),
            PR_VIEW_FIELDS.into(),
        ]
    }

    fn create_args(request: &CreatePullRequestRequest) -> Vec<String> {
        let head = if request.head_repository == request.repository {
            request.head_ref.clone()
        } else {
            format!("{}:{}", request.head_repository.owner(), request.head_ref)
        };
        let mut args = vec![
            "pr".into(),
            "create".into(),
            "--repo".into(),
            request.repository.full_name(),
            "--base".into(),
            request.base_ref.clone(),
            "--head".into(),
            head,
            "--title".into(),
            request.title.clone(),
            "--body".into(),
            request.body.clone(),
        ];
        if request.draft {
            args.push("--draft".into());
        }
        args
    }

    fn number_arg(number: u64) -> String {
        number.to_string()
    }
}

impl<R: GhRunner> GitHubOps for GitHubClient<R> {
    fn view_pull_request(
        &self,
        repository: &GitHubRepo,
        reference: &str,
    ) -> Result<PullRequest, GitHubError> {
        let output = self.run(Self::view_args(repository, reference))?;
        parse_pull_request_json(repository, &output)
    }

    fn create_pull_request(
        &self,
        request: &CreatePullRequestRequest,
    ) -> Result<PullRequest, GitHubError> {
        let output = self.run(Self::create_args(request))?;
        let (url, number) = parse_created_pull_request(&output)?;
        match self.view_pull_request(&request.repository, &number.to_string()) {
            Ok(pull_request) => Ok(pull_request),
            Err(error) => Err(GitHubError::Command {
                command: format!("gh pr view {number}"),
                message: format!("PR 已创建（{url}），但读取详情失败：{error}"),
            }),
        }
    }

    fn merge_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        method: MergeMethod,
    ) -> Result<(), GitHubError> {
        self.run(vec![
            "pr".into(),
            "merge".into(),
            Self::number_arg(number),
            "--repo".into(),
            repository.full_name(),
            method.flag().into(),
            "--delete-branch=false".into(),
        ])
        .map(|_| ())
    }

    fn review_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        action: ReviewAction,
        body: Option<&str>,
    ) -> Result<(), GitHubError> {
        let mut args = vec![
            "pr".into(),
            "review".into(),
            Self::number_arg(number),
            "--repo".into(),
            repository.full_name(),
            action.flag().into(),
        ];
        if let Some(body) = body.map(str::trim).filter(|body| !body.is_empty()) {
            args.push("--body".into());
            args.push(body.to_owned());
        }
        self.run(args).map(|_| ())
    }

    fn comment_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        body: &str,
    ) -> Result<(), GitHubError> {
        self.run(vec![
            "pr".into(),
            "comment".into(),
            Self::number_arg(number),
            "--repo".into(),
            repository.full_name(),
            "--body".into(),
            body.to_owned(),
        ])
        .map(|_| ())
    }

    fn close_pull_request(&self, repository: &GitHubRepo, number: u64) -> Result<(), GitHubError> {
        self.run(vec![
            "pr".into(),
            "close".into(),
            Self::number_arg(number),
            "--repo".into(),
            repository.full_name(),
        ])
        .map(|_| ())
    }

    fn fork_repository(&self, repository: &GitHubRepo) -> Result<GitHubRepo, GitHubError> {
        let output = self.run(vec![
            "api".into(),
            "--method".into(),
            "POST".into(),
            format!("repos/{}/forks", repository.full_name()),
        ])?;
        parse_fork_response(repository, &output)
    }

    fn clone_repository(&self, repository: &GitHubRepo, path: &Path) -> Result<(), GitHubError> {
        self.run(vec![
            "repo".into(),
            "clone".into(),
            repository.full_name(),
            path.to_string_lossy().into_owned(),
        ])?;
        Ok(())
    }
}

fn parse_fork_response(repository: &GitHubRepo, output: &str) -> Result<GitHubRepo, GitHubError> {
    let value: serde_json::Value = serde_json::from_str(output)
        .map_err(|error| GitHubError::InvalidResponse(format!("invalid fork response: {error}")))?;
    if let Some(full_name) = value.get("full_name").and_then(serde_json::Value::as_str) {
        return GitHubRepo::parse(full_name);
    }
    let owner = value
        .get("owner")
        .and_then(|owner| owner.get("login"))
        .and_then(serde_json::Value::as_str);
    let name = value.get("name").and_then(serde_json::Value::as_str);
    match (owner, name) {
        (Some(owner), Some(name)) => GitHubRepo::new(owner, name),
        _ => Err(GitHubError::InvalidResponse(format!(
            "fork response for {repository} has no repository name"
        ))),
    }
}

#[cfg(test)]
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .map(ToOwned::to_owned)
}

#[cfg(test)]
fn contains_arg(args: &[String], value: &str) -> bool {
    args.iter().any(|arg| arg == value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FakeRunner {
        responses: Mutex<VecDeque<Result<String, GitHubError>>>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl FakeRunner {
        fn new(responses: Vec<Result<String, GitHubError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl GhRunner for FakeRunner {
        fn run(&self, args: &[String]) -> Result<String, GitHubError> {
            self.calls.lock().unwrap().push(args.to_vec());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(GitHubError::Io("unexpected gh call".into())))
        }
    }

    fn pr_json(number: u64, state: &str) -> String {
        format!(
            r#"{{
                "number": {number},
                "url": "https://github.com/owner/repo/pull/{number}",
                "title": "Task PR",
                "state": "{state}",
                "isDraft": false,
                "headRefName": "company/task-abc",
                "baseRefName": "main",
                "headRefOid": "headsha",
                "headRepository": {{"name": "repo", "owner": {{"login": "owner"}}}},
                "mergeCommit": null,
                "mergedAt": null,
                "mergeable": "MERGEABLE",
                "reviewDecision": null,
                "statusCheckRollup": [],
                "commits": [{{"oid": "headsha"}}],
                "updatedAt": "2026-12-28T10:00:00Z"
            }}"#
        )
    }

    fn repo() -> GitHubRepo {
        GitHubRepo::parse("owner/repo").unwrap()
    }

    #[test]
    fn create_pull_request_prints_url_and_reads_details() {
        let runner = FakeRunner::new(vec![
            Ok("https://github.com/owner/repo/pull/17\n".into()),
            Ok(pr_json(17, "OPEN")),
        ]);
        let client = GitHubClient::new(runner);
        let request = CreatePullRequestRequest {
            repository: repo(),
            head_repository: repo(),
            head_ref: "company/task-abc".into(),
            base_ref: "main".into(),
            title: "Task PR".into(),
            body: "Task body".into(),
            draft: true,
        };
        let pr = client.create_pull_request(&request).unwrap();
        assert_eq!(pr.number, 17);
        assert_eq!(pr.head_ref, "company/task-abc");
        let calls = client.runner().calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            flag_value(&calls[0], "--head").as_deref(),
            Some("company/task-abc")
        );
        assert_eq!(flag_value(&calls[0], "--base").as_deref(), Some("main"));
        assert!(contains_arg(&calls[0], "--draft"));
        assert_eq!(flag_value(&calls[1], "--json"), Some(PR_VIEW_FIELDS.into()));
    }

    #[test]
    fn fork_pull_request_uses_owner_prefixed_head() {
        let request = CreatePullRequestRequest {
            repository: repo(),
            head_repository: GitHubRepo::parse("fork-owner/repo").unwrap(),
            head_ref: "company/task-abc".into(),
            base_ref: "main".into(),
            title: "Task PR".into(),
            body: "Task body".into(),
            draft: false,
        };
        let args = GitHubClient::<GhCli>::create_args(&request);
        assert_eq!(
            flag_value(&args, "--head").as_deref(),
            Some("fork-owner:company/task-abc")
        );
        assert!(!contains_arg(&args, "--draft"));
    }

    #[test]
    fn merge_review_comment_and_close_build_expected_commands() {
        let runner = FakeRunner::new(vec![Ok("".into()), Ok("".into()), Ok("".into())]);
        let client = GitHubClient::new(runner);
        client
            .merge_pull_request(&repo(), 5, MergeMethod::Squash)
            .unwrap();
        client
            .review_pull_request(&repo(), 5, ReviewAction::RequestChanges, Some("please fix"))
            .unwrap();
        client.comment_pull_request(&repo(), 5, "rejected").unwrap();
        let calls = client.runner().calls();
        assert_eq!(calls[0][0], "pr");
        assert_eq!(calls[0][1], "merge");
        assert!(contains_arg(&calls[0], "--squash"));
        assert_eq!(calls[1][1], "review");
        assert!(contains_arg(&calls[1], "--request-changes"));
        assert_eq!(
            flag_value(&calls[1], "--body").as_deref(),
            Some("please fix")
        );
        assert_eq!(calls[2][1], "comment");
    }

    #[test]
    fn fork_and_clone_parse_repository_results() {
        let runner = FakeRunner::new(vec![Ok(
            r#"{"full_name":"fork-owner/repo","name":"repo"}"#.into()
        )]);
        let client = GitHubClient::new(runner);
        let fork = client.fork_repository(&repo()).unwrap();
        assert_eq!(fork.full_name(), "fork-owner/repo");
        let calls = client.runner().calls();
        assert!(contains_arg(&calls[0], "POST"));
        assert!(calls[0].contains(&"repos/owner/repo/forks".to_owned()));
        let runner = FakeRunner::new(vec![Ok("".into())]);
        let client = GitHubClient::new(runner);
        client
            .clone_repository(&fork, Path::new("/tmp/fork"))
            .unwrap();
        let calls = client.runner().calls();
        assert!(contains_arg(&calls[0], "clone"));
        assert!(contains_arg(&calls[0], "fork-owner/repo"));
        assert!(contains_arg(&calls[0], "/tmp/fork"));
    }
}
