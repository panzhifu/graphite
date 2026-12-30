use super::*;
use crate::company_workbench::permission_policy::{OrgMember, OrganizationPolicy};
use crate::company_workbench::permissions::CompanyPermissions;
use crate::company_workbench::workspace_store::CompanyWorkspace;
use pg_github::{
    CheckSummary, CodeSearchItem, CreatePullRequestRequest, GitHubError, IssueComment,
    IssueCreated, IssueDetail, IssueSummary, MergeMethod, PullRequest, PullRequestListItem,
    PullRequestState, RepoSearchItem, ReviewAction,
};
use std::sync::Mutex;

struct FakeGitHub {
    calls: Mutex<Vec<String>>,
}

impl FakeGitHub {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }

    fn record(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl GitHubOps for FakeGitHub {
    fn view_pull_request(
        &self,
        repository: &GitHubRepo,
        reference: &str,
    ) -> Result<PullRequest, GitHubError> {
        self.record(format!("view_pr:{reference}"));
        Ok(PullRequest {
            repository: repository.clone(),
            number: reference.parse().unwrap_or(1),
            url: "https://github.com/owner/repo/pull/1".into(),
            title: "PR".into(),
            state: PullRequestState::Open,
            draft: false,
            head_ref: "feature".into(),
            base_ref: "main".into(),
            head_sha: "abc".into(),
            head_repository: Some(repository.clone()),
            merge_commit: None,
            merged_at: None,
            mergeable: None,
            review_decision: None,
            checks: CheckSummary::default(),
            commit_count: 1,
            updated_at: None,
        })
    }

    fn create_pull_request(
        &self,
        _request: &CreatePullRequestRequest,
    ) -> Result<PullRequest, GitHubError> {
        Err(GitHubError::Io("not used".into()))
    }

    fn merge_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
        _method: MergeMethod,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("not used".into()))
    }

    fn review_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
        _action: ReviewAction,
        _body: Option<&str>,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("not used".into()))
    }

    fn comment_pull_request(
        &self,
        repository: &GitHubRepo,
        number: u64,
        _body: &str,
    ) -> Result<(), GitHubError> {
        self.record(format!("comment_pr:{}#{number}", repository.full_name()));
        Ok(())
    }

    fn close_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("not used".into()))
    }

    fn fork_repository(&self, _repository: &GitHubRepo) -> Result<GitHubRepo, GitHubError> {
        Err(GitHubError::Io("not used".into()))
    }

    fn clone_repository(
        &self,
        _repository: &GitHubRepo,
        _path: &std::path::Path,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("not used".into()))
    }
}

impl GitHubGenericOps for FakeGitHub {
    fn search_repositories(
        &self,
        query: &str,
        _limit: u32,
    ) -> Result<Vec<RepoSearchItem>, GitHubError> {
        self.record(format!("search_repos:{query}"));
        Ok(vec![RepoSearchItem {
            full_name: "owner/repo".into(),
            description: Some("Demo".into()),
            url: "https://github.com/owner/repo".into(),
            private: false,
            fork: false,
            archived: false,
            stars: 1,
            language: Some("Rust".into()),
            updated_at: None,
        }])
    }

    fn search_issues(
        &self,
        query: &str,
        include_prs: bool,
        _limit: u32,
    ) -> Result<Vec<IssueSummary>, GitHubError> {
        self.record(format!("search_issues:{query}:include_prs={include_prs}"));
        Ok(Vec::new())
    }

    fn search_code(&self, query: &str, _limit: u32) -> Result<Vec<CodeSearchItem>, GitHubError> {
        self.record(format!("search_code:{query}"));
        Ok(Vec::new())
    }

    fn list_issues(
        &self,
        repository: &GitHubRepo,
        state: &str,
        search: Option<&str>,
        _limit: u32,
    ) -> Result<Vec<IssueSummary>, GitHubError> {
        self.record(format!(
            "list_issues:{}:{state}:{}",
            repository.full_name(),
            search.unwrap_or("")
        ));
        Ok(Vec::new())
    }

    fn view_issue(&self, repository: &GitHubRepo, number: u64) -> Result<IssueDetail, GitHubError> {
        self.record(format!("view_issue:{}#{number}", repository.full_name()));
        Ok(IssueDetail {
            repository: repository.full_name(),
            number,
            title: "Bug".into(),
            state: "OPEN".into(),
            body: "body".into(),
            url: "https://github.com/owner/repo/issues/1".into(),
            author: Some("me".into()),
            labels: Vec::new(),
            comments: vec![IssueComment {
                author: Some("you".into()),
                body: "comment".into(),
                created_at: None,
            }],
            created_at: None,
            updated_at: None,
        })
    }

    fn create_issue(
        &self,
        repository: &GitHubRepo,
        title: &str,
        _body: &str,
        labels: &[String],
    ) -> Result<IssueCreated, GitHubError> {
        self.record(format!(
            "create_issue:{}:{title}:{}",
            repository.full_name(),
            labels.join(",")
        ));
        Ok(IssueCreated {
            repository: repository.full_name(),
            number: 7,
            url: "https://github.com/owner/repo/issues/7".into(),
        })
    }

    fn comment_issue(
        &self,
        repository: &GitHubRepo,
        number: u64,
        _body: &str,
    ) -> Result<String, GitHubError> {
        self.record(format!("comment_issue:{}#{number}", repository.full_name()));
        Ok("https://github.com/owner/repo/issues/1#issuecomment-1".into())
    }

    fn list_pull_requests(
        &self,
        repository: &GitHubRepo,
        state: &str,
        _search: Option<&str>,
        _limit: u32,
    ) -> Result<Vec<PullRequestListItem>, GitHubError> {
        self.record(format!("list_prs:{}:{state}", repository.full_name()));
        Ok(Vec::new())
    }
}

fn context() -> CompanyPermissionContext {
    let mut permissions = CompanyPermissions::in_memory().unwrap();
    permissions
        .set_employee_level("operator", "GH-0001", 3)
        .unwrap();
    let org = OrganizationPolicy::new().with_members([OrgMember {
        id: "GH-0001".into(),
        manager_id: None,
        department_id: None,
    }]);
    CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org,
        workspace: CompanyWorkspace::new(std::env::temp_dir().join("graphite-github-tool-test")),
        message_depth: 0,
        session_events: None,
    }
}

#[test]
fn query_routes_search_and_lookup_actions() {
    let github = FakeGitHub::new();
    let search = query_with(
        json!({"action": "search_repositories", "query": "graphite", "limit": 5})
            .as_object()
            .unwrap(),
        &github,
    )
    .unwrap();
    assert_eq!(search["count"], 1);
    assert_eq!(search["items"][0]["full_name"], "owner/repo");

    let issues = query_with(
        json!({"action": "search_issues", "query": "repo:a/b bug", "include_prs": true})
            .as_object()
            .unwrap(),
        &github,
    )
    .unwrap();
    assert_eq!(issues["count"], 0);

    let issue = query_with(
        json!({"action": "view_issue", "repository": "owner/repo", "number": 1})
            .as_object()
            .unwrap(),
        &github,
    )
    .unwrap();
    assert_eq!(issue["issue"]["number"], 1);

    let pr = query_with(
        json!({"action": "view_pull_request", "repository": "https://github.com/owner/repo", "number": 2})
            .as_object()
            .unwrap(),
        &github,
    )
    .unwrap();
    assert_eq!(pr["pull_request"]["number"], 2);
    assert_eq!(
        github.calls(),
        vec![
            "search_repos:graphite",
            "search_issues:repo:a/b bug:include_prs=true",
            "view_issue:owner/repo#1",
            "view_pr:2",
        ]
    );
}

#[test]
fn query_rejects_unknown_actions_invalid_state_and_out_of_range_limit() {
    let github = FakeGitHub::new();
    assert!(query_with(json!({"action": "unknown"}).as_object().unwrap(), &github).is_err());
    assert!(
        query_with(
            json!({"action": "list_issues", "repository": "owner/repo", "state": "merged"})
                .as_object()
                .unwrap(),
            &github
        )
        .is_err()
    );
    assert!(
        query_with(
            json!({"action": "search_repositories", "query": "x", "limit": 51})
                .as_object()
                .unwrap(),
            &github
        )
        .is_err()
    );
    assert!(
        query_with(
            json!({"action": "search_repositories", "query": "x", "extra": 1})
                .as_object()
                .unwrap(),
            &github
        )
        .is_err()
    );
}

#[test]
fn write_routes_actions_and_records_audit() {
    let mut ctx = context();
    let github = FakeGitHub::new();
    let created = write_with(
        &mut ctx,
        json!({
            "action": "create_issue",
            "repository": "owner/repo",
            "title": "Repo issue",
            "body": "details",
            "labels": ["bug"]
        })
        .as_object()
        .unwrap(),
        &github,
    )
    .unwrap();
    assert_eq!(created["issue"]["number"], 7);
    let commented = write_with(
        &mut ctx,
        json!({
            "action": "comment_issue",
            "repository": "owner/repo",
            "number": 1,
            "body": "looks good"
        })
        .as_object()
        .unwrap(),
        &github,
    )
    .unwrap();
    assert!(commented["url"].as_str().unwrap().contains("issuecomment"));
    write_with(
        &mut ctx,
        json!({
            "action": "comment_pull_request",
            "repository": "owner/repo",
            "number": 2,
            "body": "nice"
        })
        .as_object()
        .unwrap(),
        &github,
    )
    .unwrap();
    assert_eq!(
        github.calls(),
        vec![
            "create_issue:owner/repo:Repo issue:bug",
            "comment_issue:owner/repo#1",
            "comment_pr:owner/repo#2",
        ]
    );
    let audit = ctx.permissions.audit(20).unwrap();
    for action in [
        "github.issue.create",
        "github.issue.comment",
        "github.pr.comment",
    ] {
        assert!(
            audit.iter().any(|entry| entry.action == action),
            "missing audit {action}"
        );
    }
}

#[test]
fn tool_specs_declare_risk_and_capability() {
    use pg_tool_runtime::{ListToolsContext, ToolAdapter, ToolDispatch};
    let query = <ToolAdapter<GithubQueryTool> as ToolDispatch<CompanyPermissionContext>>::spec(
        &ToolAdapter::new(GithubQueryTool),
        &ListToolsContext::default(),
    );
    assert_eq!(query.name, QUERY_NAME);
    assert_eq!(query.risk, ToolRisk::ReadOnly);
    assert_eq!(
        <GithubQueryTool as Tool<CompanyPermissionContext>>::capability(&GithubQueryTool)
            .unwrap()
            .as_str(),
        capabilities::GITHUB_READ
    );
    let write = <ToolAdapter<GithubWriteTool> as ToolDispatch<CompanyPermissionContext>>::spec(
        &ToolAdapter::new(GithubWriteTool),
        &ListToolsContext::default(),
    );
    assert_eq!(write.name, WRITE_NAME);
    assert_eq!(write.risk, ToolRisk::Network);
    assert_eq!(
        <GithubWriteTool as Tool<CompanyPermissionContext>>::capability(&GithubWriteTool)
            .unwrap()
            .as_str(),
        capabilities::GITHUB_WRITE
    );
}
