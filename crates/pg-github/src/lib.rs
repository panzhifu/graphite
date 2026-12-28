//! GitHub pull request integration built on the local `gh` CLI.
//!
//! The crate owns repository identifiers, normalized pull request snapshots and
//! command invocation. It never reads tokens or stores credentials; `gh`
//! authentication remains the single source of truth.

mod cli;
mod error;
mod model;

pub use cli::{GhCli, GhClient, GhRunner, GitHubClient, GitHubOps};
pub use error::GitHubError;
pub use model::{
    CheckSummary, CreatePullRequestRequest, GitHubRepo, MergeMethod, PR_VIEW_FIELDS, PullRequest,
    PullRequestState, ReviewAction, parse_created_pull_request, parse_pull_request_json,
    parse_pull_request_reference,
};
