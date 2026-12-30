//! Task ledger boundary.
//!
//! [`TaskRepository`] is the seam a later SQLite schema will implement;
//! [`MemoryTaskRepository`] is the vertical-slice store. Nothing here
//! claims cross-canvas ACID: document edits themselves go through the
//! unified command engine by the host, and this ledger only records
//! task status, pins, and review decisions.

use std::collections::BTreeMap;
use std::sync::Arc;

use graphite_company_model::CanvasResolver;
use pg_error::{AppError, AppResult, ErrorCode};

use super::model::TaskStatus;
use super::model::{
    AiSuggestion, DepartmentId, EmployeeId, Priority, ReviewAuthorization, ReviewOutcome, TaskId,
    TaskPullRequest,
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
}

impl<R: TaskRepository> TaskLedger<R> {
    pub fn new(repository: R) -> Self {
        Self {
            repository,
            observer: Arc::new(TaskNotificationObserver),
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
                Ok(saved)
            }
            Err(business) if !mutated => Err(business),
            Err(business) => match self.repository.update(task, expected_revision) {
                Ok(saved) => {
                    self.notify_transition(before_status, &saved);
                    Err(business)
                }
                Err(storage) => Err(storage
                    .with_field("business_outcome_code", business.code.as_str())
                    .with_field("business_outcome_message", business.message.clone())),
            },
        }
    }
}
