//! Clone or fork GitHub repositories and register them as company projects.

use std::path::{Path, PathBuf};

use graphite_company_model::Priority;
use pg_employee::directory::compat::{DirectoryCompany, Project};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_github::{GhCli, GitHubClient, GitHubOps, GitHubRepo};
use pg_worktree::WorktreeRepo;

use super::github_flow::github_error;
use super::task_project;

#[derive(Debug, Clone, Default)]
pub struct CloneProjectInput<'a> {
    pub repository: &'a str,
    pub root_path: &'a str,
    pub fork: bool,
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    pub default_branch: Option<&'a str>,
    pub priority: Priority,
}

#[derive(Debug)]
pub struct ClonedProject {
    pub project: Project,
    pub repository: GitHubRepo,
    pub fork: bool,
    pub target_repository: GitHubRepo,
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

pub fn clone_project(
    config_root: &Path,
    input: &CloneProjectInput<'_>,
) -> AppResult<ClonedProject> {
    clone_project_with(config_root, &GitHubClient::new(GhCli::new()), input)
}

pub fn clone_project_with<G: GitHubOps>(
    config_root: &Path,
    github: &G,
    input: &CloneProjectInput<'_>,
) -> AppResult<ClonedProject> {
    let repository = GitHubRepo::parse(input.repository)
        .map_err(|error| invalid(format!("无效的 GitHub 仓库：{error}")))?;
    let root = PathBuf::from(input.root_path.trim());
    if !root.is_absolute() {
        return Err(invalid("root_path 必须是绝对路径"));
    }
    if root.exists() {
        if !root.is_dir() {
            return Err(invalid("root_path 已存在且不是目录"));
        }
        let mut entries = std::fs::read_dir(&root).map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "无法读取目标目录").with_source(error)
        })?;
        if entries.next().is_some() {
            return Err(invalid("root_path 目录必须为空或不存在"));
        }
    }
    if let Some(parent) = root.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "无法创建目标父目录").with_source(error)
        })?;
    }
    let target = if input.fork {
        github.fork_repository(&repository).map_err(github_error)?
    } else {
        repository.clone()
    };
    github
        .clone_repository(&target, &root)
        .map_err(github_error)?;
    if input.fork {
        let repo = WorktreeRepo::open(&root).map_err(task_project::worktree_error)?;
        repo.ensure_remote("upstream", &repository.clone_url())
            .map_err(task_project::worktree_error)?;
    }
    let repo = WorktreeRepo::open(&root).map_err(task_project::worktree_error)?;
    let branch = match input
        .default_branch
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(branch) => branch.to_owned(),
        None => repo
            .current_branch()
            .map_err(task_project::worktree_error)?,
    };
    let name = input
        .name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| target.name().to_owned());
    let description = input.description.map(str::trim).unwrap_or("");
    let company = DirectoryCompany::open_at(config_root).map_err(|error| {
        AppError::new(
            ErrorCode::CommandRejected,
            format!("无法打开公司目录：{error}"),
        )
    })?;
    let root_text = root.to_string_lossy();
    let id = company
        .add_project(&name, &root_text, &branch, description, input.priority)
        .map_err(|error| invalid(format!("登记项目失败：{error}")))?;
    let project = company
        .project(&id)
        .map_err(|error| invalid(format!("读取登记项目失败：{error}")))?;
    Ok(ClonedProject {
        project,
        repository,
        fork: input.fork,
        target_repository: target,
    })
}

#[cfg(test)]
#[path = "project_github_tests.rs"]
mod tests;
