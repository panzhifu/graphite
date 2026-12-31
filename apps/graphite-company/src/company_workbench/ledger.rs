//! Task ledger boundary.
//!
//! [`TaskRepository`] is the seam a later SQLite schema will implement;
//! [`MemoryTaskRepository`] is the vertical-slice store. Nothing here
//! claims cross-canvas ACID: document edits themselves go through the
//! unified command engine by the host, and this ledger only records
//! task status, pins, and review decisions.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use graphite_company_model::CanvasResolver;
use pg_error::{AppError, AppResult, ErrorCode};

use super::model::TaskStatus;
use super::model::{
    AiSuggestion, DepartmentId, EmployeeId, Priority, ReviewAuthorization, ReviewOutcome, TaskId,
    TaskPullRequest,
};
use super::orchestration::{
    CURRENT_PROJECTION_VERSION, CommitBatch, CompanyEvent, DurableOrchestrator, PendingProjection,
    TASK_BOARD_PROJECTION, TaskBoardEntry, task_board_state,
};
use super::task::Task;
use super::task_notification::{TaskNotificationObserver, TaskTransitionObserver};

pub trait TaskRepository {
    fn insert(&mut self, task: Task) -> AppResult<Task>;
    fn get(&self, id: TaskId) -> AppResult<Task>;
    /// Compare-and-swap: succeeds only when the stored revision equals
    /// `expected_revision`; a mismatch is a StaleData conflict and the
    /// stored task is left untouched.
    fn update(&mut self, task: Task, expected_revision: u64) -> AppResult<Task>;
    fn list(&self) -> AppResult<Vec<Task>>;
    /// Company orchestration database path for durable task events, if any.
    fn event_log_path(&self) -> Option<&Path> {
        None
    }
}

fn conflict(task_id: TaskId, expected: u64, actual: u64) -> AppError {
    AppError::new(
        ErrorCode::StaleData,
        "task revision conflict: expected revision does not match stored revision",
    )
    .with_field("task_id", task_id.to_string())
    .with_field("expected_revision", expected.to_string())
    .with_field("actual_revision", actual.to_string())
}

pub(crate) fn conflict_error(task_id: TaskId, expected: u64, actual: u64) -> AppError {
    conflict(task_id, expected, actual)
}

#[derive(Debug, Default)]
pub struct MemoryTaskRepository {
    tasks: BTreeMap<TaskId, Task>,
}

impl MemoryTaskRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl TaskRepository for MemoryTaskRepository {
    fn insert(&mut self, task: Task) -> AppResult<Task> {
        if self.tasks.contains_key(&task.id()) {
            return Err(
                AppError::new(ErrorCode::InvalidArgument, "task already exists")
                    .with_field("task_id", task.id().to_string()),
            );
        }
        let stored = task.clone();
        self.tasks.insert(task.id(), task);
        Ok(stored)
    }

    fn get(&self, id: TaskId) -> AppResult<Task> {
        self.tasks.get(&id).cloned().ok_or_else(|| {
            AppError::new(ErrorCode::ProjectNotFound, "task not found")
                .with_field("task_id", id.to_string())
        })
    }

    fn update(&mut self, task: Task, expected_revision: u64) -> AppResult<Task> {
        let stored = self.tasks.get(&task.id()).ok_or_else(|| {
            AppError::new(ErrorCode::ProjectNotFound, "task not found")
                .with_field("task_id", task.id().to_string())
        })?;
        if stored.revision() != expected_revision || task.revision() <= expected_revision {
            return Err(conflict(task.id(), expected_revision, stored.revision()));
        }
        let saved = task.clone();
        self.tasks.insert(task.id(), task);
        Ok(saved)
    }

    fn list(&self) -> AppResult<Vec<Task>> {
        Ok(self.tasks.values().cloned().collect())
    }
}

/// Applies task transitions and persists each result through the repo.
pub struct TaskLedger<R> {
    repository: R,
    observer: Arc<dyn TaskTransitionObserver>,
    event_log: Option<PathBuf>,
}

impl<R: TaskRepository> TaskLedger<R> {
    pub fn new(repository: R) -> Self {
        let event_log = repository.event_log_path().map(Path::to_path_buf);
        Self {
            repository,
            observer: Arc::new(TaskNotificationObserver),
            event_log,
        }
    }

    fn notify_transition(&self, before: TaskStatus, after: &Task) {
        if before != after.status() {
            self.observer.task_transition(before, after);
        }
    }

    pub fn repository(&self) -> &R {
        &self.repository
    }

    pub fn repository_mut(&mut self) -> &mut R {
        &mut self.repository
    }

    pub fn create(&mut self, task: Task) -> AppResult<Task> {
        self.repository.insert(task)
    }

    pub fn get(&self, id: TaskId) -> AppResult<Task> {
        self.repository.get(id)
    }

    pub fn list(&self) -> AppResult<Vec<Task>> {
        self.repository.list()
    }

    pub fn mark_ready(&mut self, id: TaskId) -> AppResult<Task> {
        self.apply(id, |task| task.mark_ready())
    }

    /// Compare-and-swap reassignment used by the company task tool.
    pub fn reassign(
        &mut self,
        id: TaskId,
        expected_revision: u64,
        next: Option<EmployeeId>,
    ) -> AppResult<Task> {
        let before = self.repository.get(id)?;
        if before.revision() != expected_revision {
            return Err(conflict_error(id, expected_revision, before.revision()));
        }
        self.apply(id, |task| task.reassign(next))
    }

    pub fn set_department(
        &mut self,
        id: TaskId,
        expected_revision: u64,
        next: Option<DepartmentId>,
    ) -> AppResult<Task> {
        let before = self.repository.get(id)?;
        if before.revision() != expected_revision {
            return Err(conflict_error(id, expected_revision, before.revision()));
        }
        self.apply(id, |task| task.set_department(next))
    }

    pub fn set_priority(
        &mut self,
        id: TaskId,
        expected_revision: u64,
        priority: Priority,
    ) -> AppResult<Task> {
        let before = self.repository.get(id)?;
        if before.revision() != expected_revision {
            return Err(conflict_error(id, expected_revision, before.revision()));
        }
        self.apply(id, |task| task.set_priority(priority))
    }

    pub fn set_project(
        &mut self,
        id: TaskId,
        expected_revision: u64,
        next: Option<String>,
    ) -> AppResult<Task> {
        let before = self.repository.get(id)?;
        if before.revision() != expected_revision {
            return Err(conflict_error(id, expected_revision, before.revision()));
        }
        self.apply(id, |task| task.set_project(next))
    }

    pub fn start<C: CanvasResolver>(&mut self, id: TaskId, resolver: &C) -> AppResult<Task> {
        self.apply(id, |task| task.start(resolver))
    }

    /// A failed cross-canvas submit still records the Blocked transition
    /// and partial diffs, so the mutated task is persisted first.
    ///
    /// Error semantics: if the state transition mutated the task but the
    /// CAS save then fails (conflict or storage error), the storage error
    /// is returned with fields `business_outcome_code` and
    /// `business_outcome_message` carrying the original business error,
    /// so callers never lose the reason the task changed. If a business
    /// error occurs without mutating the task, it is returned directly.
    pub fn propose_completion<C: CanvasResolver>(
        &mut self,
        id: TaskId,
        resolver: &C,
    ) -> AppResult<Task> {
        let before = self.repository.get(id)?;
        let before_status = before.status();
        let expected = before.revision();
        let mut task = before;
        let result = task.propose_completion(resolver);
        self.persist(id, task, expected, before_status, result)
    }

    pub fn apply_review<C: CanvasResolver>(
        &mut self,
        id: TaskId,
        authorization: &ReviewAuthorization,
        outcome: ReviewOutcome,
        comment: Option<String>,
        resolver: &C,
    ) -> AppResult<Task> {
        let before = self.repository.get(id)?;
        let before_status = before.status();
        let expected = before.revision();
        let mut task = before;
        let result = task.apply_review(authorization, outcome, comment, resolver);
        self.persist(id, task, expected, before_status, result)
    }

    pub fn link_pull_request(
        &mut self,
        id: TaskId,
        pull_request: TaskPullRequest,
    ) -> AppResult<Task> {
        self.apply(id, |task| task.link_pull_request(pull_request))
    }

    pub fn apply_pull_request_snapshot(
        &mut self,
        id: TaskId,
        pull_request: TaskPullRequest,
    ) -> AppResult<Task> {
        self.apply(id, |task| task.apply_pull_request_snapshot(pull_request))
    }

    pub fn record_ai_suggestion(
        &mut self,
        id: TaskId,
        suggestion: AiSuggestion,
    ) -> AppResult<Task> {
        self.apply(id, |task| task.record_ai_suggestion(suggestion))
    }

    pub fn block(&mut self, id: TaskId, reason: impl Into<String>) -> AppResult<Task> {
        let reason = reason.into();
        self.apply(id, |task| task.block(reason.clone()))
    }

    pub fn resume(&mut self, id: TaskId) -> AppResult<Task> {
        self.apply(id, |task| task.resume())
    }

    pub fn cancel(&mut self, id: TaskId, reason: impl Into<String>) -> AppResult<Task> {
        let reason = reason.into();
        self.apply(id, |task| task.cancel(reason.clone()))
    }

    fn apply<F>(&mut self, id: TaskId, mutate: F) -> AppResult<Task>
    where
        F: FnOnce(&mut Task) -> AppResult<()>,
    {
        let before = self.repository.get(id)?;
        let before_status = before.status();
        let expected = before.revision();
        let mut task = before;
        let result = mutate(&mut task);
        self.persist(id, task, expected, before_status, result)
    }

    /// CAS-persists the mutated task. A task whose revision changed is
    /// always saved; storage failure after a business mutation is
    /// reported as a storage error carrying the business outcome, never
    /// silently replacing it. Unchanged tasks with a business error are
    /// not written (no revision bump happened, nothing to persist).
    fn persist(
        &mut self,
        _id: TaskId,
        task: Task,
        expected_revision: u64,
        before_status: TaskStatus,
        result: AppResult<()>,
    ) -> AppResult<Task> {
        let mutated = task.revision() != expected_revision;
        match result {
            Ok(()) => {
                let saved = self.repository.update(task, expected_revision)?;
                self.notify_transition(before_status, &saved);
                self.record_transition(before_status, &saved);
                Ok(saved)
            }
            Err(business) if !mutated => Err(business),
            Err(business) => match self.repository.update(task, expected_revision) {
                Ok(saved) => {
                    self.notify_transition(before_status, &saved);
                    self.record_transition(before_status, &saved);
                    Err(business)
                }
                Err(storage) => Err(storage
                    .with_field("business_outcome_code", business.code.as_str())
                    .with_field("business_outcome_message", business.message.clone())),
            },
        }
    }

    fn board_entries(&self) -> AppResult<Vec<TaskBoardEntry>> {
        Ok(self
            .repository
            .list()?
            .into_iter()
            .map(|task| TaskBoardEntry {
                task_id: task.id().to_string(),
                title: task.title().to_owned(),
                status: status_key(task.status()).to_owned(),
                priority: task.priority().as_str().to_owned(),
                assignee_id: task.assignee_id().map(|id| id.to_string()),
                department_id: task.department_id().map(|id| id.to_string()),
                project_id: task.project_id().map(str::to_owned),
                revision: task.revision(),
            })
            .collect())
    }

    /// Reconcile the persisted `task_board` projection and event log against
    /// the task canvas (the source of truth). Returns the number of repair
    /// events appended; an already consistent projection returns zero.
    pub fn reconcile_projection(&self) -> AppResult<usize> {
        let Some(path) = &self.event_log else {
            return Ok(0);
        };
        let entries = self.board_entries()?;
        let state = task_board_state(&entries);
        let mut orchestrator = DurableOrchestrator::open(path)?;
        let existing = orchestrator.projection(TASK_BOARD_PROJECTION)?;
        if existing.as_ref().is_some_and(|projection| {
            projection.schema_version == CURRENT_PROJECTION_VERSION && projection.state == state
        }) {
            return Ok(0);
        }
        let previous_tasks: Vec<TaskBoardEntry> = existing
            .as_ref()
            .and_then(|projection| projection.state.get("tasks").cloned())
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        let mut events = Vec::new();
        for entry in &entries {
            let previous = previous_tasks
                .iter()
                .find(|task| task.task_id == entry.task_id);
            if previous
                .is_none_or(|task| task.status != entry.status || task.revision != entry.revision)
            {
                let from = previous
                    .map(|task| task.status.clone())
                    .unwrap_or_else(|| "missing".into());
                events.push(CompanyEvent::new(
                    "task.transition",
                    entry.task_id.clone(),
                    serde_json::json!({
                        "task_id": entry.task_id,
                        "from": from,
                        "to": entry.status,
                        "revision": entry.revision,
                        "reconciled": true,
                    }),
                ));
            }
        }
        for previous in &previous_tasks {
            if !entries
                .iter()
                .any(|entry| entry.task_id == previous.task_id)
            {
                events.push(CompanyEvent::new(
                    "task.removed",
                    previous.task_id.clone(),
                    serde_json::json!({
                        "task_id": previous.task_id,
                        "previous_status": previous.status,
                        "reconciled": true,
                    }),
                ));
            }
        }
        let repaired = events.len();
        let batch = CommitBatch {
            events,
            projections: vec![PendingProjection::new(TASK_BOARD_PROJECTION, state)],
            ..Default::default()
        };
        orchestrator.commit(batch)?;
        Ok(repaired)
    }

    fn record_transition(&self, before: TaskStatus, after: &Task) {
        if before == after.status() {
            return;
        }
        let Some(path) = &self.event_log else {
            return;
        };
        let entries = match self.board_entries() {
            Ok(entries) => entries,
            Err(error) => {
                log::warn!(target: "company.task_ledger", "failed to list tasks for projection: {error}");
                return;
            }
        };
        let last_event = after.events().last();
        let event = CompanyEvent::new(
            "task.transition",
            after.id().to_string(),
            serde_json::json!({
                "task_id": after.id().to_string(),
                "from": status_key(before),
                "to": status_key(after.status()),
                "revision": after.revision(),
                "assignee_id": after.assignee_id().map(|id| id.to_string()),
                "department_id": after.department_id().map(|id| id.to_string()),
                "project_id": after.project_id(),
                "actor_id": last_event.and_then(|event| event.actor_id.clone()),
                "note": last_event.and_then(|event| event.note.clone()),
            }),
        );
        let batch = CommitBatch {
            events: vec![event],
            projections: vec![PendingProjection::new(
                TASK_BOARD_PROJECTION,
                task_board_state(&entries),
            )],
            ..Default::default()
        };
        if let Err(error) = DurableOrchestrator::open(path).and_then(|mut o| o.commit(batch)) {
            log::warn!(target: "company.task_ledger", "failed to record task transition: {error}");
        }
    }
}

fn status_key(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Proposed => "proposed",
        TaskStatus::Ready => "ready",
        TaskStatus::InProgress => "in_progress",
        TaskStatus::AwaitingDocumentReview => "awaiting_document_review",
        TaskStatus::Completed => "completed",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Cancelled => "cancelled",
    }
}
