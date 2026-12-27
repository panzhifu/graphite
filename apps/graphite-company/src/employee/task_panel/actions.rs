//! Background task actions and snapshots for the task panel.

use std::collections::HashMap;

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

#[derive(Clone)]
pub(super) struct TaskSnapshot {
    pub(super) tasks: Vec<Task>,
    pub(super) titles: HashMap<String, String>,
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
    let path = workspace
        .database_path()
        .map_err(|error| error.to_string())?;
    if !path.exists() {
        return Ok(TaskSnapshot {
            tasks: Vec::new(),
            titles,
        });
    }
    let repository = SqliteTaskRepository::open(&path).map_err(|error| error.to_string())?;
    let tasks = TaskLedger::new(repository)
        .list()
        .map_err(|error| error.to_string())?;
    Ok(TaskSnapshot { tasks, titles })
}

pub(super) fn execute(action: TaskAction) -> Result<Task, String> {
    let workspace = workspace();
    let mut ledger = open_ledger()?;
    match action {
        TaskAction::MarkReady(id) => ledger.mark_ready(id).map_err(|error| error.to_string()),
        TaskAction::Start(id) => {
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
    }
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
