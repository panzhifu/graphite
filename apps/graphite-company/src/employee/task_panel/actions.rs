//! Background task actions and snapshots for the task panel.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::company_workbench::{
    document_adapter::EngineCanvasResolver,
    ledger::TaskLedger,
    model::{EmployeeId, ReviewAuthorization, ReviewOutcome, ReviewerKind, TaskId, TaskStatus},
    sqlite_task_repository::SqliteTaskRepository,
    task::Task,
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
    pub(super) kind: String,
    pub(super) root_path: String,
    pub(super) default_branch: String,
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
}

fn workspace() -> CompanyWorkspace {
    CompanyWorkspace::new(pg_config::FileConfigStore::default_directory())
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
                        (
                            project.project_id,
                            ProjectInfo {
                                name: project.name,
                                kind: project.kind,
                                root_path: project.root_path,
                                default_branch: project.default_branch,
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
    let workspace = workspace();
    let mut ledger = open_ledger()?;
    match action {
        TaskAction::MarkReady(id) => ledger.mark_ready(id).map_err(|error| error.to_string()),
        TaskAction::Start(id) => {
            let task = ledger.get(id).map_err(|error| error.to_string())?;
            if task.project_id().is_some() {
                ensure_worktree(&task)?;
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
            ledger
                .apply_review(id, &authorization, outcome, comment, &resolver)
                .map_err(|error| error.to_string())
        }
        TaskAction::Block(id, reason) => {
            ledger.block(id, reason).map_err(|error| error.to_string())
        }
        TaskAction::Resume(id) => ledger.resume(id).map_err(|error| error.to_string()),
        TaskAction::Cancel(id, reason) => {
            ledger.cancel(id, reason).map_err(|error| error.to_string())
        }
        TaskAction::MergeProject(id) => {
            let task = ledger.get(id).map_err(|error| error.to_string())?;
            if task.status() != TaskStatus::AwaitingDocumentReview {
                return Err("请先提交审阅，再合并项目 worktree".into());
            }
            if !task.document_references().is_empty() {
                return Err("当前项目合并仅支持无文档的项目任务".into());
            }
            let worktree = project_worktree(&task)?;
            let repo = pg_worktree::WorktreeRepo::open(&worktree.repo_root)
                .map_err(|error| error.to_string())?;
            match repo
                .merge(&worktree, &pg_worktree::MergeOptions::default())
                .map_err(|error| error.to_string())?
            {
                pg_worktree::MergeOutcome::Merged { commit, .. } => {
                    let documents = workspace
                        .open_documents()
                        .map_err(|error| error.to_string())?;
                    let resolver = EngineCanvasResolver::new(documents.engine.document());
                    let authorization =
                        ReviewAuthorization::mint(EmployeeId::god(), ReviewerKind::God, None);
                    ledger
                        .apply_review(
                            id,
                            &authorization,
                            ReviewOutcome::Accepted,
                            Some(format!("项目 worktree 已合并：{commit}")),
                            &resolver,
                        )
                        .map_err(|error| error.to_string())
                }
                pg_worktree::MergeOutcome::Conflict { message } => {
                    Err(format!("合并冲突，worktree 已保留：{message}"))
                }
            }
        }
    }
}

fn project_for_task(task: &Task) -> Result<(ProjectInfo, String), String> {
    let project_id = task
        .project_id()
        .ok_or_else(|| "任务未关联项目节点".to_owned())?
        .to_owned();
    // Avoid recursively loading documents while loading a snapshot.
    let root = pg_config::FileConfigStore::default_directory();
    let company = pg_employee::directory::compat::DirectoryCompany::open_at(&root)
        .map_err(|error| error.to_string())?;
    let project = company
        .project(&project_id)
        .map_err(|error| error.to_string())?;
    if project.kind != "git_repo" {
        return Err("项目节点不是 Git 仓库，无法创建/检查/合并 worktree".into());
    }
    Ok((
        ProjectInfo {
            name: project.name,
            kind: project.kind,
            root_path: project.root_path,
            default_branch: project.default_branch,
        },
        project_id,
    ))
}

fn task_branch(task: &Task) -> String {
    let compact: String = task
        .id()
        .to_string()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    format!("company/task-{}", &compact[..compact.len().min(8)])
}

fn worktree_root() -> PathBuf {
    pg_config::FileConfigStore::default_directory()
        .join("agent-company")
        .join("worktrees")
}

fn project_worktree(task: &Task) -> Result<pg_worktree::Worktree, String> {
    let (project, _) = project_for_task(task)?;
    let repo =
        pg_worktree::WorktreeRepo::open(&project.root_path).map_err(|error| error.to_string())?;
    let branch = task_branch(task);
    let base =
        (!project.default_branch.trim().is_empty()).then_some(project.default_branch.as_str());
    repo.find_worktree(&branch, base)
        .map_err(|error| error.to_string())
}

fn ensure_worktree(task: &Task) -> Result<pg_worktree::Worktree, String> {
    if let Ok(worktree) = project_worktree(task) {
        return Ok(worktree);
    }
    let (project, _) = project_for_task(task)?;
    let repo =
        pg_worktree::WorktreeRepo::open(&project.root_path).map_err(|error| error.to_string())?;
    let branch = task_branch(task);
    let base =
        (!project.default_branch.trim().is_empty()).then_some(project.default_branch.as_str());
    repo.create_worktree(&worktree_root(), &branch, base)
        .map_err(|error| error.to_string())
}

pub(super) fn check_project(task_id: TaskId) -> Result<String, String> {
    let task = open_ledger()?
        .get(task_id)
        .map_err(|error| error.to_string())?;
    let worktree = ensure_worktree(&task)?;
    let repo =
        pg_worktree::WorktreeRepo::open(&worktree.repo_root).map_err(|error| error.to_string())?;
    let report = repo.review(&worktree).map_err(|error| error.to_string())?;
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
