//! GitHub pull request lifecycle wired into the company task ledger.
//!
//! Task status remains the local source of truth; pull request metadata is a
//! snapshot synchronized from GitHub. Merging a PR completes the task, and task
//! reviews mirror to GitHub before the local state transition is persisted.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use graphite_company_model::CanvasResolver;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_github::{
    CreatePullRequestRequest, GhCli, GitHubClient, GitHubOps, GitHubRepo, MergeMethod,
    PullRequestState, ReviewAction, parse_pull_request_reference,
};
use pg_worktree::WorktreeRepo;

use super::ledger::TaskLedger;
use super::model::{ReviewAuthorization, ReviewOutcome, TaskId, TaskPullRequest};
use super::sqlite_task_repository::SqliteTaskRepository;
use super::task::Task;
use super::task_project;

#[derive(Debug, Default)]
pub struct CreatePullRequestInput<'a> {
    pub title: Option<&'a str>,
    pub body: Option<&'a str>,
    pub commit_message: Option<&'a str>,
    pub base_ref: Option<&'a str>,
    pub draft: bool,
}

#[derive(Debug, Clone)]
pub struct GitHubTarget {
    /// Repository that receives the pull request (`upstream` for forks).
    pub base: GitHubRepo,
    /// Repository that owns the pushed head branch (`origin`).
    pub head: GitHubRepo,
}

pub(crate) fn github_error(error: pg_github::GitHubError) -> AppError {
    AppError::new(ErrorCode::CommandRejected, error.to_string())
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn default_client() -> GitHubClient<GhCli> {
    GitHubClient::new(GhCli::new())
}

fn open_ledger(config_root: &Path) -> AppResult<TaskLedger<SqliteTaskRepository>> {
    let data_dir = config_root.join("agent-company");
    std::fs::create_dir_all(&data_dir).map_err(|error| {
        AppError::new(ErrorCode::StorageIoError, "无法创建公司数据库目录").with_source(error)
    })?;
    let repository = SqliteTaskRepository::open(&data_dir.join("agent_company.db"))?;
    Ok(TaskLedger::new(repository))
}

pub fn resolve_github_target(repo: &WorktreeRepo) -> AppResult<GitHubTarget> {
    let remotes = repo.remotes().map_err(task_project::worktree_error)?;
    let origin = remotes
        .iter()
        .find(|remote| remote.name == "origin")
        .ok_or_else(|| invalid("项目缺少 origin 远程仓库"))?;
    let origin_github = GitHubRepo::parse(&origin.url)
        .map_err(|error| invalid(format!("origin 不是 GitHub 仓库：{error}")))?;
    let upstream = remotes
        .iter()
        .find(|remote| remote.name == "upstream")
        .and_then(|remote| GitHubRepo::parse(&remote.url).ok());
    let (base, head) = match upstream {
        Some(upstream) if upstream != origin_github => (upstream, origin_github.clone()),
        _ => (origin_github.clone(), origin_github),
    };
    Ok(GitHubTarget { base, head })
}

pub fn create_pull_request(
    config_root: &Path,
    task_id: TaskId,
    input: &CreatePullRequestInput<'_>,
) -> AppResult<Task> {
    create_pull_request_with(config_root, &default_client(), task_id, input)
}

pub fn create_pull_request_with<G: GitHubOps>(
    config_root: &Path,
    github: &G,
    task_id: TaskId,
    input: &CreatePullRequestInput<'_>,
) -> AppResult<Task> {
    let mut ledger = open_ledger(config_root)?;
    let task = ledger.get(task_id)?;
    if task.pull_request().is_some() {
        return Err(invalid("任务已关联 Pull Request，请先同步或关闭现有 PR"));
    }
    if task.status().is_terminal() {
        return Err(invalid("任务已结束，不能创建 Pull Request"));
    }
    let project = task_project::project_for_task(config_root, &task)?;
    let worktree = task_project::ensure_worktree(config_root, &task)?;
    let repo = WorktreeRepo::open(&project.root_path).map_err(task_project::worktree_error)?;
    let target = resolve_github_target(&repo)?;
    let title = input
        .title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| task.title());
    let commit_message = input
        .commit_message
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(title);
    repo.prepare_review(&worktree, commit_message)
        .map_err(task_project::worktree_error)?;
    if repo
        .commits_ahead(&worktree)
        .map_err(task_project::worktree_error)?
        == 0
    {
        return Err(invalid("worktree 没有可提交的改动，无法创建 Pull Request"));
    }
    let base_ref = input
        .base_ref
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if project.default_branch.trim().is_empty() {
                worktree.base_branch.clone()
            } else {
                project.default_branch.trim().to_owned()
            }
        });
    let body = input
        .body
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Task: {}\n\nTask ID: {}", task.title(), task.id()));
    repo.push_branch(&worktree, "origin")
        .map_err(task_project::worktree_error)?;
    let request = CreatePullRequestRequest {
        repository: target.base,
        head_repository: target.head,
        head_ref: worktree.branch.clone(),
        base_ref,
        title: title.to_owned(),
        body,
        draft: input.draft,
    };
    let snapshot = github.create_pull_request(&request).map_err(github_error)?;
    let link = TaskPullRequest::from_snapshot(&snapshot, now_secs());
    ledger.link_pull_request(task_id, link)
}

pub fn link_pull_request(config_root: &Path, task_id: TaskId, reference: &str) -> AppResult<Task> {
    link_pull_request_with(config_root, &default_client(), task_id, reference)
}

pub fn link_pull_request_with<G: GitHubOps>(
    config_root: &Path,
    github: &G,
    task_id: TaskId,
    reference: &str,
) -> AppResult<Task> {
    let mut ledger = open_ledger(config_root)?;
    let task = ledger.get(task_id)?;
    if task.status().is_terminal() {
        return Err(invalid("任务已结束，不能关联 Pull Request"));
    }
    let project = task_project::project_for_task(config_root, &task)?;
    let repo = WorktreeRepo::open(&project.root_path).map_err(task_project::worktree_error)?;
    let target = resolve_github_target(&repo)?;
    let (repository, reference) = parse_pull_request_reference(reference, &target.base)
        .map_err(|error| invalid(error.to_string()))?;
    let snapshot = github
        .view_pull_request(&repository, &reference)
        .map_err(github_error)?;
    let branch = task_project::branch_for_task(&task);
    if snapshot.head_ref != branch {
        return Err(invalid(format!(
            "PR head 分支 {} 与任务分支 {branch} 不一致",
            snapshot.head_ref
        )));
    }
    let link = TaskPullRequest::from_snapshot(&snapshot, now_secs());
    ledger.link_pull_request(task_id, link)
}

pub fn sync_pull_request(config_root: &Path, task_id: TaskId) -> AppResult<Task> {
    sync_pull_request_with(config_root, &default_client(), task_id)
}

pub fn sync_pull_request_with<G: GitHubOps>(
    config_root: &Path,
    github: &G,
    task_id: TaskId,
) -> AppResult<Task> {
    let mut ledger = open_ledger(config_root)?;
    let task = ledger.get(task_id)?;
    let link = task
        .pull_request()
        .ok_or_else(|| invalid("任务尚未关联 Pull Request"))?;
    let repository =
        GitHubRepo::parse(&link.repository).map_err(|error| invalid(error.to_string()))?;
    let snapshot = github
        .view_pull_request(&repository, &link.number.to_string())
        .map_err(github_error)?;
    let link = TaskPullRequest::from_snapshot(&snapshot, now_secs());
    ledger.apply_pull_request_snapshot(task_id, link)
}

pub fn close_pull_request(config_root: &Path, task_id: TaskId) -> AppResult<Task> {
    close_pull_request_with(config_root, &default_client(), task_id)
}

pub fn close_pull_request_with<G: GitHubOps>(
    config_root: &Path,
    github: &G,
    task_id: TaskId,
) -> AppResult<Task> {
    let mut ledger = open_ledger(config_root)?;
    let task = ledger.get(task_id)?;
    let link = task
        .pull_request()
        .ok_or_else(|| invalid("任务未关联 Pull Request"))?;
    let repository =
        GitHubRepo::parse(&link.repository).map_err(|error| invalid(error.to_string()))?;
    let snapshot = github
        .view_pull_request(&repository, &link.number.to_string())
        .map_err(github_error)?;
    let closed = match snapshot.state {
        PullRequestState::Open => {
            github
                .close_pull_request(&repository, link.number)
                .map_err(github_error)?;
            github
                .view_pull_request(&repository, &link.number.to_string())
                .map_err(github_error)?
        }
        PullRequestState::Merged => {
            return Err(invalid("GitHub PR 已合并，不能关闭；请同步完成或审阅任务"));
        }
        PullRequestState::Closed => snapshot,
    };
    ledger.apply_pull_request_snapshot(task_id, TaskPullRequest::from_snapshot(&closed, now_secs()))
}

/// Apply a task review, mirroring the decision to GitHub first when a PR is
/// linked. Acceptance merges an open PR; changes requests / rejections post to
/// GitHub only after the local review transition has been pre-validated.
pub fn review_task_with<G: GitHubOps, R: CanvasResolver>(
    config_root: &Path,
    github: &G,
    task_id: TaskId,
    authorization: &ReviewAuthorization,
    outcome: ReviewOutcome,
    comment: Option<String>,
    resolver: &R,
) -> AppResult<Task> {
    let mut ledger = open_ledger(config_root)?;
    let task = ledger.get(task_id)?;
    let comment = comment
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let mut preview = task.clone();
    preview.apply_review(authorization, outcome, comment.clone(), resolver)?;

    let mut synced = None;
    if let Some(link) = task.pull_request() {
        let repository =
            GitHubRepo::parse(&link.repository).map_err(|error| invalid(error.to_string()))?;
        let number = link.number;
        let mut snapshot = github
            .view_pull_request(&repository, &number.to_string())
            .map_err(github_error)?;
        match outcome {
            ReviewOutcome::Accepted => {
                if snapshot.state == PullRequestState::Open {
                    github
                        .merge_pull_request(&repository, number, MergeMethod::Merge)
                        .map_err(github_error)?;
                    snapshot = github
                        .view_pull_request(&repository, &number.to_string())
                        .map_err(github_error)?;
                }
                if snapshot.state != PullRequestState::Merged {
                    return Err(invalid("GitHub PR 不是已合并状态，无法接受任务"));
                }
            }
            ReviewOutcome::ChangesRequested => {
                if snapshot.state != PullRequestState::Open {
                    return Err(invalid("GitHub PR 不是打开状态，无法要求修改"));
                }
                request_changes(
                    github,
                    &repository,
                    number,
                    comment
                        .as_deref()
                        .unwrap_or("Changes requested by task review."),
                )?;
                snapshot = github
                    .view_pull_request(&repository, &number.to_string())
                    .map_err(github_error)?;
            }
            ReviewOutcome::Rejected => {
                if snapshot.state != PullRequestState::Open {
                    return Err(invalid("GitHub PR 不是打开状态，无法拒绝任务"));
                }
                let body = match comment.as_deref() {
                    Some(comment) => format!("Rejected by task review: {comment}"),
                    None => "Rejected by task review.".to_owned(),
                };
                github
                    .comment_pull_request(&repository, number, &body)
                    .map_err(github_error)?;
                snapshot = github
                    .view_pull_request(&repository, &number.to_string())
                    .map_err(github_error)?;
            }
        }
        synced = Some(TaskPullRequest::from_snapshot(&snapshot, now_secs()));
    }
    let reviewed = ledger.apply_review(task_id, authorization, outcome, comment, resolver)?;
    match synced {
        Some(link) => ledger.apply_pull_request_snapshot(task_id, link),
        None => Ok(reviewed),
    }
}

fn request_changes<G: GitHubOps>(
    github: &G,
    repository: &GitHubRepo,
    number: u64,
    body: &str,
) -> AppResult<()> {
    match github.review_pull_request(repository, number, ReviewAction::RequestChanges, Some(body)) {
        Ok(()) => Ok(()),
        Err(error) if is_own_pull_request(&error) => github
            .comment_pull_request(repository, number, &format!("请求修改：{body}"))
            .map_err(github_error),
        Err(error) => Err(github_error(error)),
    }
}

fn is_own_pull_request(error: &pg_github::GitHubError) -> bool {
    error
        .to_string()
        .to_ascii_lowercase()
        .contains("own pull request")
}

pub fn cancel_task_with<G: GitHubOps>(
    config_root: &Path,
    github: &G,
    task_id: TaskId,
    reason: impl Into<String>,
) -> AppResult<Task> {
    let mut ledger = open_ledger(config_root)?;
    let task = ledger.get(task_id)?;
    if task.status().is_terminal() {
        return Err(invalid("任务已结束，不能取消"));
    }
    if let Some(link) = task.pull_request() {
        let repository =
            GitHubRepo::parse(&link.repository).map_err(|error| invalid(error.to_string()))?;
        let snapshot = github
            .view_pull_request(&repository, &link.number.to_string())
            .map_err(github_error)?;
        match snapshot.state {
            PullRequestState::Open => {
                github
                    .close_pull_request(&repository, link.number)
                    .map_err(github_error)?;
                let closed = github
                    .view_pull_request(&repository, &link.number.to_string())
                    .map_err(github_error)?;
                ledger.apply_pull_request_snapshot(
                    task_id,
                    TaskPullRequest::from_snapshot(&closed, now_secs()),
                )?;
            }
            PullRequestState::Merged => {
                return Err(invalid("GitHub PR 已合并，不能取消任务；请同步完成任务"));
            }
            PullRequestState::Closed => {}
        }
    }
    ledger.cancel(task_id, reason.into())
}

#[cfg(test)]
#[path = "github_flow_tests.rs"]
mod tests;
