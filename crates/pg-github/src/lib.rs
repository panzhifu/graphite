//! GitHub pull request integration built on the local `gh` CLI.
//!
//! The crate owns repository identifiers, normalized pull request snapshots and
//! command invocation. It never reads tokens or stores credentials; `gh`
//! authentication remains the single source of truth.

mod cli;
mod error;
mod generic;
mod generic_cli;
mod model;

pub use cli::{GhCli, GhClient, GhRunner, GitHubClient, GitHubOps};
pub use error::GitHubError;
pub use generic::{
    CODE_SEARCH_FIELDS, CodeSearchItem, ISSUE_LIST_FIELDS, ISSUE_SEARCH_FIELDS, ISSUE_VIEW_FIELDS,
    IssueComment, IssueCreated, IssueDetail, IssueSummary, PR_LIST_FIELDS, PullRequestListItem,
    REPO_SEARCH_FIELDS, RepoSearchItem, parse_code_search, parse_created_issue, parse_issue_list,
    parse_issue_search, parse_issue_view, parse_pr_list, parse_repo_search,
};
pub use generic_cli::GitHubGenericOps;
pub use model::{
    CheckSummary, CreatePullRequestRequest, GitHubRepo, MergeMethod, PR_VIEW_FIELDS, PullRequest,
    PullRequestState, ReviewAction, parse_created_pull_request, parse_pull_request_json,
    parse_pull_request_reference,
};
