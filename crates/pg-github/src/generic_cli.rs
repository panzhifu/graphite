//! Generic GitHub operations built on the same `gh` CLI runner as PR flows.

use crate::GitHubError;
use crate::cli::{GhRunner, GitHubClient};
use crate::generic::{
    CODE_SEARCH_FIELDS, CodeSearchItem, ISSUE_LIST_FIELDS, ISSUE_SEARCH_FIELDS, ISSUE_VIEW_FIELDS,
    IssueCreated, IssueDetail, IssueSummary, PR_LIST_FIELDS, PullRequestListItem,
    REPO_SEARCH_FIELDS, RepoSearchItem, parse_code_search, parse_created_issue, parse_issue_list,
    parse_issue_search, parse_issue_view, parse_pr_list, parse_repo_search,
};
use crate::model::GitHubRepo;

pub trait GitHubGenericOps {
    fn search_repositories(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<RepoSearchItem>, GitHubError>;

    fn search_issues(
        &self,
        query: &str,
        include_prs: bool,
        limit: u32,
    ) -> Result<Vec<IssueSummary>, GitHubError>;

    fn search_code(&self, query: &str, limit: u32) -> Result<Vec<CodeSearchItem>, GitHubError>;

    fn list_issues(
        &self,
        repository: &GitHubRepo,
        state: &str,
        search: Option<&str>,
        limit: u32,
    ) -> Result<Vec<IssueSummary>, GitHubError>;

    fn view_issue(&self, repository: &GitHubRepo, number: u64) -> Result<IssueDetail, GitHubError>;

    fn create_issue(
        &self,
        repository: &GitHubRepo,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<IssueCreated, GitHubError>;

    fn comment_issue(
        &self,
        repository: &GitHubRepo,
        number: u64,
        body: &str,
    ) -> Result<String, GitHubError>;

    fn list_pull_requests(
        &self,
        repository: &GitHubRepo,
        state: &str,
        search: Option<&str>,
        limit: u32,
    ) -> Result<Vec<PullRequestListItem>, GitHubError>;
}

fn query_tokens(query: &str) -> Result<Vec<String>, GitHubError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in query.trim().chars() {
        match ch {
            '"' => quoted = !quoted,
            value if value.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            value => current.push(value),
        }
    }
    if quoted {
        return Err(GitHubError::InvalidArgument(
            "unterminated quote in search query".into(),
        ));
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return Err(GitHubError::InvalidArgument(
            "search query must not be empty".into(),
        ));
    }
    Ok(tokens)
}

fn limit_value(limit: u32) -> String {
    limit.clamp(1, 100).to_string()
}

impl<R: GhRunner> GitHubClient<R> {
    fn search_args(
        scope: &[&str],
        query: &str,
        limit: u32,
        fields: &str,
    ) -> Result<Vec<String>, GitHubError> {
        let mut args: Vec<String> = vec!["search".into()];
        args.extend(scope.iter().map(|value| (*value).to_owned()));
        args.extend(query_tokens(query)?);
        args.extend([
            "--limit".into(),
            limit_value(limit),
            "--json".into(),
            fields.into(),
        ]);
        Ok(args)
    }
}

impl<R: GhRunner> GitHubGenericOps for GitHubClient<R> {
    fn search_repositories(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<RepoSearchItem>, GitHubError> {
        let output = self.run(Self::search_args(
            &["repos"],
            query,
            limit,
            REPO_SEARCH_FIELDS,
        )?)?;
        parse_repo_search(&output)
    }

    fn search_issues(
        &self,
        query: &str,
        include_prs: bool,
        limit: u32,
    ) -> Result<Vec<IssueSummary>, GitHubError> {
        let mut args = Self::search_args(&["issues"], query, limit, ISSUE_SEARCH_FIELDS)?;
        if include_prs {
            let json_index = args.len().saturating_sub(2);
            args.insert(json_index, "--include-prs".into());
        }
        let output = self.run(args)?;
        parse_issue_search(&output)
    }

    fn search_code(&self, query: &str, limit: u32) -> Result<Vec<CodeSearchItem>, GitHubError> {
        let output = self.run(Self::search_args(
            &["code"],
            query,
            limit,
            CODE_SEARCH_FIELDS,
        )?)?;
        parse_code_search(&output)
    }

    fn list_issues(
        &self,
        repository: &GitHubRepo,
        state: &str,
        search: Option<&str>,
        limit: u32,
    ) -> Result<Vec<IssueSummary>, GitHubError> {
        let mut args = vec![
            "issue".into(),
            "list".into(),
            "--repo".into(),
            repository.full_name(),
            "--state".into(),
            state.to_owned(),
            "--limit".into(),
            limit_value(limit),
            "--json".into(),
            ISSUE_LIST_FIELDS.into(),
        ];
        if let Some(search) = search.map(str::trim).filter(|value| !value.is_empty()) {
            args.push("--search".into());
            args.push(search.to_owned());
        }
        let output = self.run(args)?;
        parse_issue_list(&output, repository)
    }

    fn view_issue(&self, repository: &GitHubRepo, number: u64) -> Result<IssueDetail, GitHubError> {
        let output = self.run(vec![
            "issue".into(),
            "view".into(),
            number.to_string(),
            "--repo".into(),
            repository.full_name(),
            "--json".into(),
            ISSUE_VIEW_FIELDS.into(),
        ])?;
        parse_issue_view(repository, &output)
    }

    fn create_issue(
        &self,
        repository: &GitHubRepo,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<IssueCreated, GitHubError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(GitHubError::InvalidArgument(
                "issue title must not be empty".into(),
            ));
        }
        let mut args = vec![
            "issue".into(),
            "create".into(),
            "--repo".into(),
            repository.full_name(),
            "--title".into(),
            title.to_owned(),
            "--body".into(),
            body.to_owned(),
        ];
        for label in labels
            .iter()
            .map(|label| label.trim())
            .filter(|label| !label.is_empty())
        {
            args.push("--label".into());
            args.push(label.to_owned());
        }
        let output = self.run(args)?;
        parse_created_issue(&output)
    }

    fn comment_issue(
        &self,
        repository: &GitHubRepo,
        number: u64,
        body: &str,
    ) -> Result<String, GitHubError> {
        let body = body.trim();
        if body.is_empty() {
            return Err(GitHubError::InvalidArgument(
                "comment body must not be empty".into(),
            ));
        }
        let output = self.run(vec![
            "issue".into(),
            "comment".into(),
            number.to_string(),
            "--repo".into(),
            repository.full_name(),
            "--body".into(),
            body.to_owned(),
        ])?;
        Ok(output.trim().to_owned())
    }

    fn list_pull_requests(
        &self,
        repository: &GitHubRepo,
        state: &str,
        search: Option<&str>,
        limit: u32,
    ) -> Result<Vec<PullRequestListItem>, GitHubError> {
        let mut args = vec![
            "pr".into(),
            "list".into(),
            "--repo".into(),
            repository.full_name(),
            "--state".into(),
            state.to_owned(),
            "--limit".into(),
            limit_value(limit),
            "--json".into(),
            PR_LIST_FIELDS.into(),
        ];
        if let Some(search) = search.map(str::trim).filter(|value| !value.is_empty()) {
            args.push("--search".into());
            args.push(search.to_owned());
        }
        let output = self.run(args)?;
        parse_pr_list(&output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GhRunner;
    use crate::cli::GitHubClient;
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

    #[test]
    fn query_tokens_keeps_quoted_phrases_and_rejects_empty() {
        assert_eq!(
            query_tokens("repo:cli/cli \"vim plugin\"").unwrap(),
            vec!["repo:cli/cli", "vim plugin"]
        );
        assert!(query_tokens("   ").is_err());
        assert!(query_tokens("\"unterminated").is_err());
    }

    #[test]
    fn search_and_issue_commands_build_expected_args() {
        let runner = FakeRunner::new(vec![
            Ok(r#"[{"fullName":"owner/repo","url":"https://github.com/owner/repo"}]"#.into()),
            Ok(r#"[{"repository":{"nameWithOwner":"owner/repo"},"number":1,"title":"Bug","state":"open","url":"https://github.com/owner/repo/issues/1"}]"#.into()),
            Ok("https://github.com/owner/repo/issues/42\n".into()),
            Ok("https://github.com/owner/repo/issues/1#issuecomment-9\n".into()),
        ]);
        let client = GitHubClient::new(runner);
        let repos = client.search_repositories("owner/repo", 5).unwrap();
        assert_eq!(repos[0].full_name, "owner/repo");
        let issues = client
            .search_issues("repo:owner/repo bug", true, 5)
            .unwrap();
        assert_eq!(issues[0].number, 1);
        let repo = GitHubRepo::parse("owner/repo").unwrap();
        let created = client
            .create_issue(&repo, "Title", "Body", &["bug".into()])
            .unwrap();
        assert_eq!(created.number, 42);
        let url = client.comment_issue(&repo, 1, "looks good").unwrap();
        assert!(url.contains("issuecomment-9"));
        let calls = client.runner().calls();
        assert_eq!(calls[0][0], "search");
        assert_eq!(calls[0][1], "repos");
        assert!(calls[0].iter().any(|arg| arg == "owner/repo"));
        assert!(calls[1].iter().any(|arg| arg == "--include-prs"));
        assert_eq!(calls[2][1], "create");
        assert!(calls[2].iter().any(|arg| arg == "--label"));
        assert_eq!(calls[3][1], "comment");
    }

    #[test]
    fn list_and_view_commands_build_expected_args() {
        let runner = FakeRunner::new(vec![
            Ok(r#"[{"number":2,"title":"Open","state":"OPEN","url":"https://github.com/owner/repo/issues/2","comments":[],"labels":[]}]"#.into()),
            Ok(r#"{"number":2,"title":"Open","state":"OPEN","body":"body","url":"https://github.com/owner/repo/issues/2","comments":[],"labels":[]}"#.into()),
            Ok(r#"[{"number":3,"title":"PR","state":"OPEN","url":"https://github.com/owner/repo/pull/3","headRefName":"feature","baseRefName":"main","isDraft":false}]"#.into()),
        ]);
        let client = GitHubClient::new(runner);
        let repo = GitHubRepo::parse("owner/repo").unwrap();
        let issues = client
            .list_issues(&repo, "open", Some("label:bug"), 10)
            .unwrap();
        assert_eq!(issues[0].number, 2);
        let detail = client.view_issue(&repo, 2).unwrap();
        assert_eq!(detail.body, "body");
        let prs = client.list_pull_requests(&repo, "open", None, 10).unwrap();
        assert_eq!(prs[0].head_ref, "feature");
        let calls = client.runner().calls();
        assert_eq!(calls[0][1], "list");
        assert!(calls[0].iter().any(|arg| arg == "label:bug"));
        assert_eq!(calls[1][1], "view");
        assert_eq!(calls[2][1], "list");
        assert_eq!(calls[2][1], "list");
    }
}
