//! Background task actions and snapshots for the task panel.

use std::collections::HashMap;

use pg_config::FileConfigStore;
use pg_employee::directory::compat::{Department, DirectoryCompany, Profile};
use pg_github::{GhCli, GitHubClient};

use crate::company_workbench::{
    canvas_task_repository::CanvasTaskRepository,
    document_adapter::EngineCanvasResolver,
    github_flow::{self, CreatePullRequestInput},
    ledger::TaskLedger,
    model::{
        DepartmentId, EmployeeId, Priority, ReviewAuthorization, ReviewOutcome, ReviewerKind,
        TaskEvent, TaskId, TaskStatus,
    },
    task::Task,
    task_project,
    workspace_store::CompanyWorkspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskFilter {
    All,
    Todo,
    InProgress,
    Review,
    Completed,
    Blocked,
    Cancelled,
}

impl TaskFilter {
    pub(super) const ALL: [Self; 7] = [
        Self::All,
        Self::Todo,
        Self::InProgress,
        Self::Review,
        Self::Completed,
        Self::Blocked,
        Self::Cancelled,
    ];

    /// Board lanes share the status grouping with list tabs (without `All`).
    pub(super) const LANES: [Self; 6] = [
        Self::Todo,
        Self::InProgress,
        Self::Review,
        Self::Completed,
        Self::Blocked,
        Self::Cancelled,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Todo => "待开始",
            Self::InProgress => "进行中",
            Self::Review => "待审阅",
            Self::Completed => "已完成",
            Self::Blocked => "已阻塞",
            Self::Cancelled => "已取消",
        }
    }

    pub(super) fn matches(self, status: TaskStatus) -> bool {
        match self {
            Self::All => true,
            Self::Todo => matches!(status, TaskStatus::Proposed | TaskStatus::Ready),
            Self::InProgress => status == TaskStatus::InProgress,
            Self::Review => status == TaskStatus::AwaitingDocumentReview,
            Self::Completed => status == TaskStatus::Completed,
            Self::Blocked => status == TaskStatus::Blocked,
            Self::Cancelled => status == TaskStatus::Cancelled,
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Review => "review",
            Self::Completed => "completed",
            Self::Blocked => "blocked",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|filter| filter.key() == key)
    }

    /// Board lane that owns a task status.
    pub(super) fn of_status(status: TaskStatus) -> Self {
        Self::LANES
            .into_iter()
            .find(|lane| lane.matches(status))
            .unwrap_or(Self::Todo)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PriorityFilter {
    All,
    Only(Priority),
}

impl PriorityFilter {
    pub(super) fn matches(self, task: &Task) -> bool {
        match self {
            Self::All => true,
            Self::Only(priority) => task.priority() == priority,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DepartmentFilter {
    All,
    Unassigned,
    Department(String),
}

impl DepartmentFilter {
    pub(super) fn matches(&self, task: &Task) -> bool {
        match self {
            Self::All => true,
            Self::Unassigned => task.department_id().is_none(),
            Self::Department(id) => task
                .department_id()
                .is_some_and(|value| value.as_str() == id),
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DocumentChoice {
    pub(super) reference: graphite_company_model::CanvasRef,
    pub(super) title: String,
}

#[derive(Clone)]
pub(super) struct TaskSnapshot {
    pub(super) tasks: Vec<Task>,
    pub(super) titles: HashMap<String, String>,
    pub(super) documents: Vec<DocumentChoice>,
    pub(super) projects: HashMap<String, ProjectInfo>,
    pub(super) employees: Vec<Profile>,
    pub(super) departments: Vec<Department>,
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

    pub(super) fn employee_name(&self, id: &str) -> String {
        self.employees
            .iter()
            .find(|profile| profile.employee_id == id)
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| id.to_owned())
    }

    pub(super) fn department_label(&self, id: &str) -> String {
        self.departments
            .iter()
            .find(|department| department.id.to_string() == id)
            .map(|department| format!("{id} · {}", department.name))
            .unwrap_or_else(|| id.to_owned())
    }

    pub(super) fn department_name(&self, id: &str) -> Option<&str> {
        self.departments
            .iter()
            .find(|department| department.id.to_string() == id)
            .map(|department| department.name.as_str())
    }

    pub(super) fn employee_in_department(
        &self,
        employee_id: &str,
        department_id: Option<&str>,
    ) -> bool {
        let Some(department_id) = department_id else {
            return false;
        };
        let Some(name) = self.department_name(department_id) else {
            return false;
        };
        self.employees
            .iter()
            .find(|profile| profile.employee_id == employee_id)
            .is_some_and(|profile| profile.department.as_deref() == Some(name))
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TaskAction {
    Create(Box<super::create::CreateTaskInput>),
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
    SetDepartment(TaskId, u64, Option<String>),
    SetPriority(TaskId, u64, Priority),
}

fn workspace() -> CompanyWorkspace {
    CompanyWorkspace::new(FileConfigStore::default_directory())
}

fn open_ledger() -> Result<TaskLedger<CanvasTaskRepository>, String> {
    let workspace = workspace();
    let repository =
        CanvasTaskRepository::open_in_workspace(&workspace).map_err(|error| error.to_string())?;
    Ok(TaskLedger::new(repository))
}

pub(super) fn sort_tasks(tasks: &mut [&Task]) {
    tasks.sort_by(|a, b| {
        b.priority()
            .cmp(&a.priority())
            .then_with(|| a.id().cmp(&b.id()))
    });
}

pub(super) fn load_snapshot() -> Result<TaskSnapshot, String> {
    let workspace = workspace();
    let documents = workspace
        .open_documents()
        .map(|documents| documents.list().unwrap_or_default())
        .unwrap_or_default();
    let titles = documents
        .iter()
        .map(|doc| (doc.document_id.to_string(), doc.title.clone()))
        .collect::<HashMap<_, _>>();
    let document_choices = documents
        .iter()
        .map(|doc| DocumentChoice {
            reference: doc.reference(),
            title: doc.title.clone(),
        })
        .collect();
    let company = DirectoryCompany::open_at(&workspace.config_root).ok();
    let employees = company
        .as_ref()
        .and_then(|company| company.profiles().ok())
        .unwrap_or_default();
    let departments = company
        .as_ref()
        .and_then(|company| company.organization().ok())
        .map(|organization| organization.departments)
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
    let repository =
        CanvasTaskRepository::open_in_workspace(&workspace).map_err(|error| error.to_string())?;
    let tasks = TaskLedger::new(repository)
        .list()
        .map_err(|error| error.to_string())?;
    Ok(TaskSnapshot {
        tasks,
        titles,
        documents: document_choices,
        projects,
        employees,
        departments,
    })
}

pub(super) fn execute(action: TaskAction) -> Result<Task, String> {
    let root = FileConfigStore::default_directory();
    let workspace = CompanyWorkspace::new(root.clone());
    let github = GitHubClient::new(GhCli::new());
    let mut ledger = open_ledger()?;
    match action {
        TaskAction::Create(input) => super::create::create_task(*input),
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
                    let snapshot = company
                        .directory()
                        .snapshot()
                        .map_err(|error| format!("无法读取员工总览：{error}"))?;
                    let task = ledger.get(id).map_err(|error| error.to_string())?;
                    let Some(department_id) = task.department_id() else {
                        return Err("请先为任务设置部门，再分派负责人".into());
                    };
                    let department_id: i64 = department_id
                        .as_str()
                        .parse()
                        .map_err(|_| "任务部门编号无效".to_owned())?;
                    let assignee_department = snapshot
                        .employees
                        .iter()
                        .find(|node| node.employee_id.as_str() == employee.as_str())
                        .and_then(|node| node.profile.department.as_ref().map(|dept| dept.id));
                    if assignee_department != Some(department_id) {
                        return Err("禁止跨部门分派：负责人必须属于任务所在部门".into());
                    }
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
        TaskAction::SetPriority(id, expected, priority) => ledger
            .set_priority(id, expected, priority)
            .map_err(|error| error.to_string()),
        TaskAction::SetDepartment(id, expected, department_id) => {
            let department = match department_id {
                Some(raw) => {
                    let id: i64 = raw.parse().map_err(|_| "部门编号无效".to_owned())?;
                    let company = DirectoryCompany::open_at(&root)
                        .map_err(|error| format!("无法打开公司目录：{error}"))?;
                    let snapshot = company
                        .directory()
                        .snapshot()
                        .map_err(|error| format!("无法读取员工总览：{error}"))?;
                    let found = snapshot
                        .department(id)
                        .ok_or_else(|| format!("找不到部门 {id}"))?;
                    Some(
                        DepartmentId::new(found.id.to_string())
                            .map_err(|error| error.to_string())?,
                    )
                }
                None => None,
            };
            ledger
                .set_department(id, expected, department)
                .map_err(|error| error.to_string())
        }
    }
}

pub(super) fn event_summary(event: &TaskEvent) -> String {
    let transition = match event.from {
        Some(from) => format!(
            "{} → {}",
            super::status_label(from),
            super::status_label(event.to)
        ),
        None => format!("创建 · {}", super::status_label(event.to)),
    };
    let actor = event.actor_id.as_deref().unwrap_or("system");
    match event
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
    {
        Some(note) => format!("{transition} · {actor} · {note}"),
        None => format!("{transition} · {actor}"),
    }
}

pub(super) fn task_matches_query(task: &Task, snapshot: &TaskSnapshot, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let mut haystack = String::new();
    haystack.push_str(task.title());
    haystack.push(' ');
    haystack.push_str(&task.id().to_string());
    if let Some(reason) = task.blocked_reason() {
        haystack.push(' ');
        haystack.push_str(reason);
    }
    if let Some(assignee) = task.assignee_id() {
        haystack.push(' ');
        haystack.push_str(&snapshot.employee_label(assignee.as_str()));
    }
    if let Some(project_id) = task.project_id() {
        haystack.push(' ');
        haystack.push_str(project_id);
        if let Some(project) = snapshot.projects.get(project_id) {
            haystack.push(' ');
            haystack.push_str(&project.name);
        }
    }
    for event in task.events() {
        if let Some(actor) = &event.actor_id {
            haystack.push(' ');
            haystack.push_str(actor);
        }
        if let Some(note) = &event.note {
            haystack.push(' ');
            haystack.push_str(note);
        }
    }
    haystack.to_lowercase().contains(&query)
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
    fn filters_group_task_statuses_into_lanes() {
        assert!(TaskFilter::All.matches(TaskStatus::Blocked));
        assert!(TaskFilter::Todo.matches(TaskStatus::Proposed));
        assert!(TaskFilter::Todo.matches(TaskStatus::Ready));
        assert!(!TaskFilter::Todo.matches(TaskStatus::Completed));
        assert!(TaskFilter::InProgress.matches(TaskStatus::InProgress));
        assert!(!TaskFilter::InProgress.matches(TaskStatus::Blocked));
        assert!(TaskFilter::Review.matches(TaskStatus::AwaitingDocumentReview));
        assert!(TaskFilter::Completed.matches(TaskStatus::Completed));
        assert!(TaskFilter::Blocked.matches(TaskStatus::Blocked));
        assert!(TaskFilter::Cancelled.matches(TaskStatus::Cancelled));
        assert_eq!(TaskFilter::ALL.len(), 7);
        assert_eq!(TaskFilter::LANES.len(), 6);
    }

    #[test]
    fn filter_keys_round_trip_and_status_lanes_map() {
        for filter in TaskFilter::ALL {
            assert_eq!(TaskFilter::from_key(filter.key()), Some(filter));
        }
        assert_eq!(TaskFilter::from_key("unknown"), None);
        assert_eq!(
            TaskFilter::of_status(TaskStatus::Proposed),
            TaskFilter::Todo
        );
        assert_eq!(TaskFilter::of_status(TaskStatus::Ready), TaskFilter::Todo);
        assert_eq!(
            TaskFilter::of_status(TaskStatus::InProgress),
            TaskFilter::InProgress
        );
        assert_eq!(
            TaskFilter::of_status(TaskStatus::AwaitingDocumentReview),
            TaskFilter::Review
        );
        assert_eq!(
            TaskFilter::of_status(TaskStatus::Completed),
            TaskFilter::Completed
        );
        assert_eq!(
            TaskFilter::of_status(TaskStatus::Blocked),
            TaskFilter::Blocked
        );
        assert_eq!(
            TaskFilter::of_status(TaskStatus::Cancelled),
            TaskFilter::Cancelled
        );
    }

    #[test]
    fn task_search_matches_title_id_and_blocked_reason() {
        let snapshot = TaskSnapshot {
            tasks: Vec::new(),
            titles: HashMap::new(),
            documents: Vec::new(),
            projects: HashMap::new(),
            employees: Vec::new(),
            departments: Vec::new(),
        };
        let task = Task::new("修复登录问题", None, None, Vec::new()).unwrap();
        assert!(task_matches_query(&task, &snapshot, ""));
        assert!(task_matches_query(&task, &snapshot, "登录"));
        assert!(task_matches_query(
            &task,
            &snapshot,
            &task.id().to_string().to_lowercase()
        ));
        assert!(!task_matches_query(&task, &snapshot, "部署"));
        let mut blocked = Task::new("部署脚本", None, None, Vec::new()).unwrap();
        blocked.block("等待审批").unwrap();
        assert!(task_matches_query(&blocked, &snapshot, "审批"));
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

    #[test]
    fn priority_filter_matches_task_priority() {
        let normal = Task::new("普通任务", None, None, Vec::new()).unwrap();
        let urgent = Task::new("紧急任务", None, None, Vec::new())
            .unwrap()
            .with_priority(Priority::Urgent);
        assert!(PriorityFilter::All.matches(&normal));
        assert!(PriorityFilter::Only(Priority::Normal).matches(&normal));
        assert!(!PriorityFilter::Only(Priority::High).matches(&normal));
        assert!(PriorityFilter::Only(Priority::Urgent).matches(&urgent));
    }

    #[test]
    fn tasks_sort_by_priority_descending() {
        let low = Task::new("低", None, None, Vec::new())
            .unwrap()
            .with_priority(Priority::Low);
        let urgent = Task::new("紧急", None, None, Vec::new())
            .unwrap()
            .with_priority(Priority::Urgent);
        let high = Task::new("高", None, None, Vec::new())
            .unwrap()
            .with_priority(Priority::High);
        let normal = Task::new("普通", None, None, Vec::new()).unwrap();
        let mut tasks = vec![&low, &normal, &urgent, &high];
        sort_tasks(&mut tasks);
        let titles: Vec<&str> = tasks.iter().map(|task| task.title()).collect();
        assert_eq!(titles, ["紧急", "高", "普通", "低"]);
    }
}
