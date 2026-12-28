//! Background task actions and snapshots for the task panel.

use std::collections::HashMap;

use pg_config::FileConfigStore;
use pg_github::{GhCli, GitHubClient};

use crate::company_workbench::{
    document_adapter::EngineCanvasResolver,
    github_flow::{self, CreatePullRequestInput},
    ledger::TaskLedger,
    model::{EmployeeId, ReviewAuthorization, ReviewOutcome, ReviewerKind, TaskId, TaskStatus},
    sqlite_task_repository::SqliteTaskRepository,
    task::Task,
    task_project,
    workspace_store::CompanyWorkspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskFilter {
    All,
    Active,
    Review,
    Done,
    Cancelled,
}

impl TaskFilter {
    pub(super) const ALL: [Self; 5] = [
        Self::All,
        Self::Active,
        Self::Review,
        Self::Done,
        Self::Cancelled,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Active => "进行中",
            Self::Review => "待审阅",
            Self::Done => "已完成",
            Self::Cancelled => "已取消",
        }
    }

    pub(super) fn matches(self, status: TaskStatus) -> bool {
        match self {
            Self::All => true,
            Self::Active => matches!(
                status,
                TaskStatus::Proposed
                    | TaskStatus::Ready
                    | TaskStatus::InProgress
                    | TaskStatus::Blocked
            ),
            Self::Review => status == TaskStatus::AwaitingDocumentReview,
            Self::Done => status == TaskStatus::Completed,
            Self::Cancelled => status == TaskStatus::Cancelled,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ProjectInfo {
    pub(super) name: String,
    pub(super) root_path: String,
    pub(super) github_base: Option<String>,
    pub(super) github_head: Option<String>,
}

#[derive(Clone)]
pub(super) struct TaskSnapshot {
    pub(super) tasks: Vec<Task>,
    pub(super) titles: HashMap<String, String>,
    pub(super) projects: HashMap<String, ProjectInfo>,
}

impl TaskSnapshot {
    pub(super) fn title_of(&self, reference: graphite_company_model::CanvasRef) -> String {
        self.titles
            .get(&reference.node_id.to_string())
            .cloned()
            .unwrap_or_else(|| format!("文档 {}", reference.node_id))
    }
}

pub(super) enum TaskAction {
    MarkReady(TaskId),
    Start(TaskId),
    ProposeCompletion(TaskId),
    Review(TaskId, ReviewOutcome, Option<String>),
    Block(TaskId, String),
    Resume(TaskId),
    Cancel(TaskId, String),
    MergeProject(TaskId),
    CreatePullRequest(TaskId),
    SyncPullRequest(TaskId),
}

fn workspace() -> CompanyWorkspace {
    CompanyWorkspace::new(FileConfigStore::default_directory())
}

fn open_ledger() -> Result<TaskLedger<SqliteTaskRepository>, String> {
    let workspace = workspace();
    let path = workspace
        .database_path()
        .map_err(|error| error.to_string())?;
    if !path.exists() {
        return Err("任务数据库尚未创建".into());
    }
    let repository = SqliteTaskRepository::open(&path).map_err(|error| error.to_string())?;
    Ok(TaskLedger::new(repository))
}

pub(super) fn load_snapshot() -> Result<TaskSnapshot, String> {
    let workspace = workspace();
    let titles = workspace
        .open_documents()
        .map(|documents| {
            documents
                .list()
                .unwrap_or_default()
                .into_iter()
                .map(|doc| (doc.document_id.to_string(), doc.title))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let projects =
        pg_employee::directory::compat::DirectoryCompany::open_at(&workspace.config_root)
            .ok()
            .and_then(|company| company.projects().ok())
            .map(|projects| {
                projects
                    .into_iter()
                    .map(|project| {
                        let github = pg_worktree::WorktreeRepo::open(&project.root_path)
                            .ok()
                            .and_then(|repo| github_flow::resolve_github_target(&repo).ok())
                            .map(|target| {
                                (Some(target.base.full_name()), Some(target.head.full_name()))
                            })
                            .unwrap_or((None, None));
                        (
                            project.project_id,
                            ProjectInfo {
                                name: project.name,
                                root_path: project.root_path,
                                github_base: github.0,
                                github_head: github.1,
                            },
                        )
                    })
                    .collect::<HashMap<_, _>>()
            })
            .unwrap_or_default();
    let path = workspace
        .database_path()
        .map_err(|error| error.to_string())?;
    if !path.exists() {
        return Ok(TaskSnapshot {
            tasks: Vec::new(),
            titles,
            projects,
        });
    }
    let repository = SqliteTaskRepository::open(&path).map_err(|error| error.to_string())?;
    let tasks = TaskLedger::new(repository)
        .list()
        .map_err(|error| error.to_string())?;
    Ok(TaskSnapshot {
        tasks,
        titles,
        projects,
    })
}

pub(super) fn execute(action: TaskAction) -> Result<Task, String> {
    let root = FileConfigStore::default_directory();
    let workspace = CompanyWorkspace::new(root.clone());
    let github = GitHubClient::new(GhCli::new());
    let mut ledger = open_ledger()?;
    match action {
        TaskAction::MarkReady(id) => ledger.mark_ready(id).map_err(|error| error.to_string()),
        TaskAction::Start(id) => {
            let task = ledger.get(id).map_err(|error| error.to_string())?;
            if task.project_id().is_some() {
                task_project::ensure_worktree(&root, &task).map_err(|error| error.to_string())?;
            }
            let documents = workspace
                .open_documents()
                .map_err(|error| error.to_string())?;
            let resolver = EngineCanvasResolver::new(documents.engine.document());
            ledger
                .start(id, &resolver)
                .map_err(|error| error.to_string())
        }
        TaskAction::ProposeCompletion(id) => {
            let documents = workspace
                .open_documents()
                .map_err(|error| error.to_string())?;
            let resolver = EngineCanvasResolver::new(documents.engine.document());
            ledger
                .propose_completion(id, &resolver)
                .map_err(|error| error.to_string())
        }
        TaskAction::Review(id, outcome, comment) => {
            let documents = workspace
                .open_documents()
                .map_err(|error| error.to_string())?;
            let resolver = EngineCanvasResolver::new(documents.engine.document());
            let authorization =
                ReviewAuthorization::mint(EmployeeId::god(), ReviewerKind::God, None);
            github_flow::review_task_with(
                &root,
                &github,
                id,
                &authorization,
                outcome,
                comment,
                &resolver,
            )
            .map_err(|error| error.to_string())
        }
        TaskAction::Block(id, reason) => {
            ledger.block(id, reason).map_err(|error| error.to_string())
        }
        TaskAction::Resume(id) => ledger.resume(id).map_err(|error| error.to_string()),
        TaskAction::Cancel(id, reason) => github_flow::cancel_task_with(&root, &github, id, reason)
            .map_err(|error| error.to_string()),
        TaskAction::MergeProject(id) => {
            let task = ledger.get(id).map_err(|error| error.to_string())?;
            if task.status() != TaskStatus::AwaitingDocumentReview {
                return Err("请先提交审阅，再合并项目 worktree".into());
            }
            if !task.document_references().is_empty() {
                return Err("当前项目合并仅支持无文档的项目任务".into());
            }
            let documents = workspace
                .open_documents()
                .map_err(|error| error.to_string())?;
            let resolver = EngineCanvasResolver::new(documents.engine.document());
            let authorization =
                ReviewAuthorization::mint(EmployeeId::god(), ReviewerKind::God, None);
            if task.pull_request().is_some() {
                return github_flow::review_task_with(
                    &root,
                    &github,
                    id,
                    &authorization,
                    ReviewOutcome::Accepted,
                    Some("合并 GitHub Pull Request".into()),
                    &resolver,
                )
                .map_err(|error| error.to_string());
            }
            let worktree =
                task_project::ensure_worktree(&root, &task).map_err(|error| error.to_string())?;
            let repo = pg_worktree::WorktreeRepo::open(&worktree.repo_root)
                .map_err(|error| error.to_string())?;
            match repo
                .merge(&worktree, &pg_worktree::MergeOptions::default())
                .map_err(|error| error.to_string())?
            {
                pg_worktree::MergeOutcome::Merged { commit, .. } => ledger
                    .apply_review(
                        id,
                        &authorization,
                        ReviewOutcome::Accepted,
                        Some(format!("项目 worktree 已合并：{commit}")),
                        &resolver,
                    )
                    .map_err(|error| error.to_string()),
                pg_worktree::MergeOutcome::Conflict { message } => {
                    Err(format!("合并冲突，worktree 已保留：{message}"))
                }
            }
        }
        TaskAction::CreatePullRequest(id) => {
            github_flow::create_pull_request(&root, id, &CreatePullRequestInput::default())
                .map_err(|error| error.to_string())
        }
        TaskAction::SyncPullRequest(id) => {
            github_flow::sync_pull_request(&root, id).map_err(|error| error.to_string())
        }
    }
}

pub(super) fn check_project(task_id: TaskId) -> Result<String, String> {
    let root = FileConfigStore::default_directory();
    let task = open_ledger()?
        .get(task_id)
        .map_err(|error| error.to_string())?;
    let report = task_project::review_worktree(&root, &task).map_err(|error| error.to_string())?;
    let mut out = format!(
        "worktree: {}\nbranch: {}\nbase: {}\nhead: {}\n{}",
        report.worktree.path.display(),
        report.worktree.branch,
        report.worktree.base_branch,
        report.head_commit,
        report.diff_stat
    );
    for file in &report.changed_files {
        out.push_str(&format!("\n{} {}", file.status, file.path));
    }
    if !report.patch.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(&report.patch.chars().take(20_000).collect::<String>());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_group_task_statuses() {
        assert!(TaskFilter::All.matches(TaskStatus::Blocked));
        assert!(!TaskFilter::Active.matches(TaskStatus::Completed));
        assert!(TaskFilter::Review.matches(TaskStatus::AwaitingDocumentReview));
        assert!(TaskFilter::Done.matches(TaskStatus::Completed));
        assert!(TaskFilter::Cancelled.matches(TaskStatus::Cancelled));
    }
}
