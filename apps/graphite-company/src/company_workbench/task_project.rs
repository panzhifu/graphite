//! Task project resolution and Git worktree helpers shared by UI and tools.

use std::path::{Path, PathBuf};

use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_worktree::{ReviewReport, Worktree, WorktreeError, WorktreeRepo};

use super::task::Task;

#[derive(Debug, Clone)]
pub struct TaskProject {
    pub project_id: String,
    pub name: String,
    pub root_path: PathBuf,
    pub default_branch: String,
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

pub(crate) fn worktree_error(error: WorktreeError) -> AppError {
    match error {
        WorktreeError::InvalidArgument(message) => invalid(message),
        WorktreeError::NotGitRepository(_) => {
            invalid("项目目录不是 Git 仓库，无法创建/检查/合并 worktree")
        }
        other => AppError::new(ErrorCode::CommandRejected, other.to_string()),
    }
}

pub fn validate_active_project(config_root: &Path, project_id: &str) -> AppResult<String> {
    let key = project_id.trim();
    if key.is_empty() {
        return Err(invalid("project_id must not be empty"));
    }
    let company = DirectoryCompany::open_at(config_root).map_err(|error| {
        AppError::new(
            ErrorCode::CommandRejected,
            format!("无法打开公司目录：{error}"),
        )
    })?;
    let project = company
        .project(key)
        .map_err(|error| invalid(format!("unknown project_id: {error}")))?;
    if project.status != "active" {
        return Err(invalid("project must be active"));
    }
    Ok(project.project_id)
}

pub fn project_for_task(config_root: &Path, task: &Task) -> AppResult<TaskProject> {
    let project_id = task
        .project_id()
        .ok_or_else(|| invalid("任务未关联项目节点"))?;
    let company = DirectoryCompany::open_at(config_root).map_err(|error| {
        AppError::new(
            ErrorCode::CommandRejected,
            format!("无法打开公司目录：{error}"),
        )
    })?;
    let project = company
        .project(project_id)
        .map_err(|error| invalid(format!("未知项目节点 {project_id}：{error}")))?;
    let root_path = PathBuf::from(&project.root_path);
    if !root_path.join(".git").exists() {
        return Err(invalid(
            "项目目录不是 Git 仓库，无法创建/检查/合并 worktree",
        ));
    }
    Ok(TaskProject {
        project_id: project_id.to_owned(),
        name: project.name,
        root_path,
        default_branch: project.default_branch,
    })
}

pub fn branch_for_task(task: &Task) -> String {
    let compact: String = task
        .id()
        .to_string()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    format!("company/task-{}", &compact[..compact.len().min(8)])
}

pub fn worktree_root(config_root: &Path) -> PathBuf {
    config_root.join("agent-company").join("worktrees")
}

fn base_branch(project: &TaskProject) -> Option<&str> {
    let branch = project.default_branch.trim();
    (!branch.is_empty()).then_some(branch)
}

pub fn find_worktree(config_root: &Path, task: &Task) -> AppResult<Option<Worktree>> {
    let project = project_for_task(config_root, task)?;
    let repo = WorktreeRepo::open(&project.root_path).map_err(worktree_error)?;
    match repo.find_worktree(&branch_for_task(task), base_branch(&project)) {
        Ok(worktree) => Ok(Some(worktree)),
        Err(WorktreeError::BranchNotFound(_)) => Ok(None),
        Err(error) => Err(worktree_error(error)),
    }
}

pub fn ensure_worktree(config_root: &Path, task: &Task) -> AppResult<Worktree> {
    if let Some(worktree) = find_worktree(config_root, task)? {
        return Ok(worktree);
    }
    let project = project_for_task(config_root, task)?;
    let repo = WorktreeRepo::open(&project.root_path).map_err(worktree_error)?;
    repo.create_worktree(
        &worktree_root(config_root),
        &branch_for_task(task),
        base_branch(&project),
    )
    .map_err(worktree_error)
}

pub fn review_worktree(config_root: &Path, task: &Task) -> AppResult<ReviewReport> {
    let worktree = ensure_worktree(config_root, task)?;
    let repo = WorktreeRepo::open(&worktree.repo_root).map_err(worktree_error)?;
    repo.review(&worktree).map_err(worktree_error)
}
