//! Background task actions and snapshots for the task panel.

use std::collections::HashMap;

use pg_config::FileConfigStore;
use pg_employee::directory::compat::{DirectoryCompany, Profile};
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AssigneeFilter {
    All,
    Unassigned,
    Employee(String),
}

impl AssigneeFilter {
    pub(super) fn matches(&self, task: &Task) -> bool {
        match self {
            Self::All => true,
            Self::Unassigned => task.assignee_id().is_none(),
            Self::Employee(id) => task
                .assignee_id()
                .is_some_and(|assignee| assignee.as_str() == id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProjectFilter {
    All,
    Unassigned,
    Project(String),
}

impl ProjectFilter {
    pub(super) fn matches(&self, task: &Task) -> bool {
        match self {
            Self::All => true,
            Self::Unassigned => task.project_id().is_none(),
            Self::Project(id) => task.project_id() == Some(id.as_str()),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ProjectInfo {
    pub(super) name: String,
    pub(super) root_path: String,
    pub(super) description: String,
    pub(super) status: String,
    pub(super) github_base: Option<String>,
    pub(super) github_head: Option<String>,
}

#[derive(Clone)]
pub(super) struct TaskSnapshot {
    pub(super) tasks: Vec<Task>,
    pub(super) titles: HashMap<String, String>,
    pub(super) projects: HashMap<String, ProjectInfo>,
    pub(super) employees: Vec<Profile>,
}

impl TaskSnapshot {
    pub(super) fn title_of(&self, reference: graphite_company_model::CanvasRef) -> String {
        self.titles
            .get(&reference.node_id.to_string())
            .cloned()
            .unwrap_or_else(|| format!("文档 {}", reference.node_id))
    }

    pub(super) fn employee_label(&self, id: &str) -> String {
        self.employees
            .iter()
            .find(|profile| profile.employee_id == id)
            .map(|profile| format!("{id} · {}", profile.name))
            .unwrap_or_else(|| id.to_owned())
    }

    pub(super) fn project_choices(&self) -> Vec<(&str, &ProjectInfo)> {
        let mut choices: Vec<_> = self
            .projects
            .iter()
            .filter(|(_, project)| project.status == "active")
            .map(|(id, project)| (id.as_str(), project))
            .collect();
        choices.sort_by(|a, b| a.0.cmp(b.0));
        choices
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
    Assign(TaskId, u64, Option<String>),
    SetProject(TaskId, u64, Option<String>),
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
    let company = DirectoryCompany::open_at(&workspace.config_root).ok();
    let employees = company
        .as_ref()
        .and_then(|company| company.profiles().ok())
        .unwrap_or_default();
    let projects = company
        .as_ref()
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
                            description: project.description,
                            status: project.status,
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
            employees,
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
        employees,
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
        TaskAction::Assign(id, expected, next) => {
            let next = match next {
                Some(raw) => {
                    let employee = EmployeeId::new(raw).map_err(|error| error.to_string())?;
                    let company = DirectoryCompany::open_at(&root)
                        .map_err(|error| format!("无法打开公司目录：{error}"))?;
                    company
                        .profile(employee.as_str(), false)
                        .map_err(|error| format!("无效负责人：{error}"))?;
                    Some(employee)
                }
                None => None,
            };
            ledger
                .reassign(id, expected, next)
                .map_err(|error| error.to_string())
        }
        TaskAction::SetProject(id, expected, project_id) => {
            let project_id = match project_id {
                Some(project_id) => Some(
                    task_project::validate_active_project(&root, &project_id)
                        .map_err(|error| error.to_string())?,
                ),
                None => None,
            };
            ledger
                .set_project(id, expected, project_id)
                .map_err(|error| error.to_string())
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

    #[test]
    fn relation_filters_match_assignee_and_project() {
        let unassigned = Task::new("未分派", None, None, Vec::new()).unwrap();
        let assigned = Task::new(
            "已分派",
            None,
            Some(EmployeeId::new("GH-0002").unwrap()),
            Vec::new(),
        )
        .unwrap()
        .with_project(Some("PRJ-0001".into()));
        assert!(AssigneeFilter::All.matches(&assigned));
        assert!(AssigneeFilter::Unassigned.matches(&unassigned));
        assert!(AssigneeFilter::Employee("GH-0002".into()).matches(&assigned));
        assert!(!AssigneeFilter::Employee("GH-0003".into()).matches(&assigned));
        assert!(ProjectFilter::Unassigned.matches(&unassigned));
        assert!(ProjectFilter::Project("PRJ-0001".into()).matches(&assigned));
        assert!(!ProjectFilter::Project("PRJ-0002".into()).matches(&assigned));
    }
}
