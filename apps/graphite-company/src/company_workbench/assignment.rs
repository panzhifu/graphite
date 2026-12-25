use pg_error::{AppError, ErrorCode};
use pg_history::{
    BusinessChange, BusinessHandler, BusinessReceipt, BusinessRejection, HistoryDirection,
};

use super::{TaskLedger, TaskRepository};
use crate::company_workbench::{
    model::{EmployeeId, TaskId},
    task::Task,
};

const OPERATION: &str = "company.task.assign";
const IMPLEMENTATION: u32 = 1;
const PREFIX: &str = "company.task/";

fn encode(assignee: Option<&EmployeeId>) -> Result<Vec<u8>, BusinessRejection> {
    if let Some(id) = assignee
        && (id.as_str().is_empty() || id.as_str().trim() != id.as_str())
    {
        return Err(BusinessRejection::Rejected);
    }
    serde_json::to_vec(&assignee).map_err(|_| BusinessRejection::Rejected)
}

pub fn assignment_change(
    id: TaskId,
    expected_version: u64,
    next: Option<&EmployeeId>,
) -> Result<BusinessChange, BusinessRejection> {
    Ok(BusinessChange {
        operation: OPERATION.into(),
        implementation: IMPLEMENTATION,
        target: format!("{PREFIX}{id}"),
        expected_version,
        payload: encode(next)?,
    })
}

struct AssignmentHistory<'a, R, F> {
    ledger: &'a mut TaskLedger<R>,
    authorize: F,
}

impl<R: TaskRepository> TaskLedger<R> {
    pub fn assignment_history<F>(&mut self, authorize: F) -> impl BusinessHandler
    where
        F: Fn(HistoryDirection, &Task, Option<&EmployeeId>) -> bool,
    {
        AssignmentHistory {
            ledger: self,
            authorize,
        }
    }
}

impl<R, F> AssignmentHistory<'_, R, F>
where
    R: TaskRepository,
    F: Fn(HistoryDirection, &Task, Option<&EmployeeId>) -> bool,
{
    fn prepare(
        &self,
        direction: HistoryDirection,
        change: &BusinessChange,
    ) -> Result<(Task, Option<EmployeeId>), BusinessRejection> {
        if change.operation != OPERATION || change.implementation != IMPLEMENTATION {
            return Err(BusinessRejection::MissingHandler);
        }
        let id = change
            .target
            .strip_prefix(PREFIX)
            .and_then(|key| TaskId::parse(key).ok())
            .filter(|id| format!("{PREFIX}{id}") == change.target)
            .ok_or(BusinessRejection::Rejected)?;
        let next: Option<EmployeeId> =
            serde_json::from_slice(&change.payload).map_err(|_| BusinessRejection::Rejected)?;
        if encode(next.as_ref())? != change.payload {
            return Err(BusinessRejection::Rejected);
        }
        let task = self
            .ledger
            .get(id)
            .map_err(|_| BusinessRejection::Rejected)?;
        if !(self.authorize)(direction, &task, next.as_ref()) {
            return Err(BusinessRejection::PermissionDenied);
        }
        if task.revision() != change.expected_version {
            return Err(BusinessRejection::VersionConflict);
        }
        if task.status().is_terminal() || task.revision() >= i64::MAX as u64 {
            return Err(BusinessRejection::Rejected);
        }
        Ok((task, next))
    }

    fn commit(
        &mut self,
        direction: HistoryDirection,
        change: &BusinessChange,
    ) -> Result<BusinessReceipt, BusinessRejection> {
        let (mut task, next) = self.prepare(direction, change)?;
        let payload = encode(task.assignee_id())?;
        task.reassign(next)
            .map_err(|_| BusinessRejection::Rejected)?;
        let version = task.revision();
        let saved = self
            .ledger
            .repository
            .update(task, change.expected_version)
            .map_err(write_error)?;
        if saved.revision() != version {
            return Err(BusinessRejection::Unconfirmed);
        }
        Ok(BusinessReceipt { version, payload })
    }
}

fn write_error(error: AppError) -> BusinessRejection {
    match error.code {
        ErrorCode::StaleData => BusinessRejection::VersionConflict,
        ErrorCode::PermissionDenied => BusinessRejection::PermissionDenied,
        ErrorCode::ProjectNotFound | ErrorCode::CommandRejected => BusinessRejection::Rejected,
        _ if error
            .fields
            .get("commit_state")
            .is_some_and(|s| s == "not_committed") =>
        {
            BusinessRejection::Rejected
        }
        _ => BusinessRejection::Unconfirmed,
    }
}

fn report(direction: HistoryDirection, reason: &BusinessRejection) {
    log::warn!(target: "company.assignment", "phase={direction:?} reason={reason:?}");
}

impl<R, F> BusinessHandler for AssignmentHistory<'_, R, F>
where
    R: TaskRepository,
    F: Fn(HistoryDirection, &Task, Option<&EmployeeId>) -> bool,
{
    fn check(
        &self,
        direction: HistoryDirection,
        change: &BusinessChange,
    ) -> Result<(), BusinessRejection> {
        self.prepare(direction, change)
            .map(|_| ())
            .inspect_err(|reason| report(direction, reason))
    }

    fn apply(
        &mut self,
        direction: HistoryDirection,
        change: &BusinessChange,
    ) -> Result<BusinessReceipt, BusinessRejection> {
        self.commit(direction, change)
            .inspect_err(|reason| report(direction, reason))
    }
}

#[cfg(test)]
#[path = "assignment_tests.rs"]
mod tests;
