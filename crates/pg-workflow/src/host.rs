use std::{collections::HashMap, sync::Mutex};

use pg_model::Document;

use crate::{
    cancellation::WorkflowCancellation,
    error::WorkflowError,
    model::{
        ExecutionEvent, ExecutionRequest, ExecutionState, ExecutionStatus, RunId, StepOutcome,
    },
    runtime::WorkflowRuntime,
};

struct RunHandle {
    session: crate::model::WorkflowSession,
    cancel: WorkflowCancellation,
}

/// Owns all active workflow runs. Agent tools receive cloned snapshots only.
pub struct WorkflowHost {
    runtime: WorkflowRuntime,
    runs: Mutex<HashMap<RunId, RunHandle>>,
}

impl WorkflowHost {
    pub fn new(runtime: WorkflowRuntime) -> Self {
        Self {
            runtime,
            runs: Mutex::new(HashMap::new()),
        }
    }

    pub fn start(
        &self,
        document: &Document,
        request: ExecutionRequest,
    ) -> Result<RunId, WorkflowError> {
        let session = self.runtime.start(document, request)?;
        let id = session.run.id;
        let mut runs = self.lock()?;
        runs.insert(
            id,
            RunHandle {
                session,
                cancel: WorkflowCancellation::default(),
            },
        );
        Ok(id)
    }

    pub fn status(&self, run_id: &str) -> Result<ExecutionState, WorkflowError> {
        let id = RunId::parse(run_id)?;
        let runs = self.lock()?;
        runs.get(&id)
            .map(|handle| handle.session.run.clone())
            .ok_or(WorkflowError::UnknownRun { run: id })
    }

    pub fn events(&self, run_id: &str, since: usize) -> Result<Vec<ExecutionEvent>, WorkflowError> {
        let state = self.status(run_id)?;
        Ok(state.events.into_iter().skip(since).collect())
    }

    pub fn step(&self, run_id: &str) -> Result<StepOutcome, WorkflowError> {
        let id = RunId::parse(run_id)?;
        let mut runs = self.lock()?;
        let handle = runs
            .get_mut(&id)
            .ok_or(WorkflowError::UnknownRun { run: id })?;
        let cancel = handle.cancel.clone();
        self.runtime.step_with_cancel(&mut handle.session, &cancel)
    }

    pub fn run_to_completion(&self, run_id: &str) -> Result<StepOutcome, WorkflowError> {
        let id = RunId::parse(run_id)?;
        let mut runs = self.lock()?;
        let handle = runs
            .get_mut(&id)
            .ok_or(WorkflowError::UnknownRun { run: id })?;
        let cancel = handle.cancel.clone();
        self.runtime
            .run_to_completion_with_cancel(&mut handle.session, &cancel)
    }

    pub fn cancel(&self, run_id: &str) -> Result<(), WorkflowError> {
        let id = RunId::parse(run_id)?;
        let mut runs = self.lock()?;
        let handle = runs
            .get_mut(&id)
            .ok_or(WorkflowError::UnknownRun { run: id })?;
        handle.cancel.cancel();
        cancel_run(&mut handle.session)
    }

    pub fn cancel_all(&self) -> usize {
        let Ok(mut runs) = self.lock() else {
            return 0;
        };
        let mut cancelled = 0usize;
        for handle in runs.values_mut() {
            if handle.session.run.is_finished() {
                continue;
            }
            handle.cancel.cancel();
            if cancel_run(&mut handle.session).is_ok() {
                cancelled += 1;
            }
        }
        cancelled
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<RunId, RunHandle>>, WorkflowError> {
        self.runs.lock().map_err(|_| WorkflowError::InvalidRequest {
            reason: "workflow host lock poisoned".into(),
        })
    }
}

impl Default for WorkflowHost {
    fn default() -> Self {
        Self::new(WorkflowRuntime::new())
    }
}

fn cancel_run(session: &mut crate::model::WorkflowSession) -> Result<(), WorkflowError> {
    if session.run.status == ExecutionStatus::Cancelled {
        return Ok(());
    }
    session.run.status = ExecutionStatus::Cancelled;
    session.run.current.clear();
    if session
        .run
        .events
        .iter()
        .any(|event| matches!(event, ExecutionEvent::RunCancelled { .. }))
    {
        return Ok(());
    }
    crate::runtime::push_cancelled_event(&mut session.run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_run_is_rejected() {
        let host = WorkflowHost::default();
        let error = host
            .status("00000000-0000-0000-0000-000000000001")
            .unwrap_err();
        assert!(matches!(error, WorkflowError::UnknownRun { .. }));
    }
}
