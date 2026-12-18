use crate::{
    cancellation::WorkflowCancellation,
    error::WorkflowError,
    executor::{NodeExecutionContext, NodeExecutorRegistry},
    model::{
        ExecutionEvent, ExecutionPlan, ExecutionRequest, ExecutionState, ExecutionStatus,
        ExecutionStatus as Status, NodeOutcome, RunId, StepOutcome, WORKFLOW_SCHEMA_VERSION,
        WorkflowSession,
    },
};
use pg_error::StructuredError;
use pg_model::{Document, NodeId};

pub struct WorkflowRuntime {
    executors: NodeExecutorRegistry,
}

impl Default for WorkflowRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkflowRuntime {
    pub fn new() -> Self {
        Self {
            executors: NodeExecutorRegistry::with_builtins(),
        }
    }

    pub fn with_executors(executors: NodeExecutorRegistry) -> Self {
        Self { executors }
    }

    pub fn executors(&self) -> &NodeExecutorRegistry {
        &self.executors
    }

    pub fn executors_mut(&mut self) -> &mut NodeExecutorRegistry {
        &mut self.executors
    }

    pub fn start(
        &self,
        document: &Document,
        request: ExecutionRequest,
    ) -> Result<WorkflowSession, WorkflowError> {
        if request.budget.max_steps() == 0 || request.budget.max_events() == 0 {
            return Err(WorkflowError::InvalidRequest {
                reason: "execution budget must be positive".into(),
            });
        }

        let plan = ExecutionPlan::from_document(document, request.entry)?;
        let run_id = RunId::new();
        let mut run = ExecutionState {
            schema_version: WORKFLOW_SCHEMA_VERSION,
            id: run_id,
            document: document.id,
            entry: request.entry,
            status: ExecutionStatus::Running,
            current: vec![request.entry],
            completed: Vec::new(),
            state: request.initial_state,
            variables: Default::default(),
            budget: request.budget,
            steps: 0,
            events: Vec::new(),
        };
        push_event(
            &mut run,
            ExecutionEvent::RunStarted {
                run: run_id,
                document: document.id,
                entry: request.entry,
            },
        )?;
        Ok(WorkflowSession { run, plan })
    }

    pub fn step(&self, session: &mut WorkflowSession) -> Result<StepOutcome, WorkflowError> {
        self.step_with_cancel(session, &WorkflowCancellation::default())
    }

    pub fn step_with_cancel(
        &self,
        session: &mut WorkflowSession,
        cancel: &WorkflowCancellation,
    ) -> Result<StepOutcome, WorkflowError> {
        let WorkflowSession { run, plan } = session;
        if cancel.is_cancelled() {
            return cancel_run(run);
        }
        match run.status {
            Status::Running => {}
            Status::Waiting => run.status = Status::Running,
            Status::Completed | Status::Failed | Status::Cancelled => {
                return Err(WorkflowError::RunNotRunnable { status: run.status });
            }
        }

        let current = std::mem::take(&mut run.current);
        if current.is_empty() {
            complete_run(run)?;
            return Ok(StepOutcome::Completed);
        }

        let run_id = run.id;
        let mut next_frontier = Vec::new();

        for node_id in current {
            if cancel.is_cancelled() {
                return cancel_run(run);
            }
            if run.steps >= run.budget.max_steps() {
                run.status = ExecutionStatus::Failed;
                return Err(WorkflowError::BudgetExceeded {
                    limit: run.budget.max_steps(),
                });
            }

            let node = plan
                .node(node_id)
                .cloned()
                .ok_or(WorkflowError::UnknownNode { node: node_id })?;
            push_event(
                run,
                ExecutionEvent::NodeStarted {
                    run: run_id,
                    node: node_id,
                    kind: node.kind,
                },
            )?;
            run.steps += 1;

            let outcome = {
                let Some(executor) = self.executors.executor_for(node.kind) else {
                    let error = WorkflowError::ExecutorNotFound {
                        node: node_id,
                        kind: node.kind,
                    };
                    record_node_failure(run, node_id, &error)?;
                    return Err(error);
                };
                let mut context = NodeExecutionContext {
                    run_id,
                    node: &node,
                    state: &mut run.state,
                    variables: &mut run.variables,
                };
                executor.execute(&mut context)
            };

            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    record_node_failure(run, node_id, &error)?;
                    return Err(error);
                }
            };

            match outcome {
                NodeOutcome::Continue { output, next } => {
                    push_event(
                        run,
                        ExecutionEvent::NodeCompleted {
                            run: run_id,
                            node: node_id,
                            output,
                        },
                    )?;
                    mark_completed(run, node_id);
                    let targets = if next.is_empty() {
                        node.outgoing
                            .iter()
                            .filter(|edge| !edge.hidden)
                            .map(|edge| edge.target)
                            .collect::<Vec<_>>()
                    } else {
                        next
                    };
                    extend_unique(plan, &mut next_frontier, targets)?;
                }
                NodeOutcome::Branch {
                    branch,
                    target,
                    output,
                } => {
                    if !plan.contains(target) {
                        let error = WorkflowError::UnknownNode { node: target };
                        record_node_failure(run, node_id, &error)?;
                        return Err(error);
                    }
                    push_event(
                        run,
                        ExecutionEvent::BranchTaken {
                            run: run_id,
                            node: node_id,
                            branch,
                            target,
                        },
                    )?;
                    push_event(
                        run,
                        ExecutionEvent::NodeCompleted {
                            run: run_id,
                            node: node_id,
                            output,
                        },
                    )?;
                    mark_completed(run, node_id);
                    extend_unique(plan, &mut next_frontier, vec![target])?;
                }
                NodeOutcome::Wait { reason } => {
                    push_event(
                        run,
                        ExecutionEvent::NodeWaiting {
                            run: run_id,
                            node: node_id,
                            reason,
                        },
                    )?;
                    run.current = vec![node_id];
                    run.status = ExecutionStatus::Waiting;
                    return Ok(StepOutcome::Waiting);
                }
                NodeOutcome::Finish { output } => {
                    push_event(
                        run,
                        ExecutionEvent::NodeCompleted {
                            run: run_id,
                            node: node_id,
                            output,
                        },
                    )?;
                    mark_completed(run, node_id);
                    next_frontier.clear();
                    complete_run(run)?;
                    return Ok(StepOutcome::Completed);
                }
                NodeOutcome::Fail { code, message } => {
                    push_event(
                        run,
                        ExecutionEvent::NodeFailed {
                            run: run_id,
                            node: node_id,
                            code: code.clone(),
                            message: message.clone(),
                        },
                    )?;
                    run.status = ExecutionStatus::Failed;
                    return Err(WorkflowError::NodeFailed {
                        node: node_id,
                        code,
                        message,
                    });
                }
            }
        }

        run.current = next_frontier;
        if run.current.is_empty() {
            complete_run(run)?;
            Ok(StepOutcome::Completed)
        } else {
            Ok(StepOutcome::Advanced)
        }
    }

    pub fn run_to_completion(&self, session: &mut WorkflowSession) -> Result<(), WorkflowError> {
        self.run_to_completion_with_cancel(session, &WorkflowCancellation::default())
            .map(|_| ())
    }

    pub fn run_to_completion_with_cancel(
        &self,
        session: &mut WorkflowSession,
        cancel: &WorkflowCancellation,
    ) -> Result<StepOutcome, WorkflowError> {
        loop {
            if cancel.is_cancelled() {
                return cancel_run(&mut session.run);
            }
            match self.step_with_cancel(session, cancel)? {
                StepOutcome::Advanced => continue,
                outcome @ (StepOutcome::Waiting | StepOutcome::Completed) => return Ok(outcome),
            }
        }
    }
}

fn push_event(run: &mut ExecutionState, event: ExecutionEvent) -> Result<(), WorkflowError> {
    if run.events.len() >= run.budget.max_events() {
        run.status = ExecutionStatus::Failed;
        return Err(WorkflowError::BudgetExceeded {
            limit: run.budget.max_events(),
        });
    }
    run.events.push(event);
    Ok(())
}

pub(crate) fn push_cancelled_event(run: &mut ExecutionState) -> Result<(), WorkflowError> {
    push_event(
        run,
        ExecutionEvent::RunCancelled {
            run: run.id,
            steps: run.steps,
        },
    )
}

fn cancel_run(run: &mut ExecutionState) -> Result<StepOutcome, WorkflowError> {
    if run.status != Status::Cancelled {
        run.status = Status::Cancelled;
        run.current.clear();
        push_cancelled_event(run)?;
    }
    Err(WorkflowError::Cancelled { run: run.id })
}

fn complete_run(run: &mut ExecutionState) -> Result<(), WorkflowError> {
    if run.status == ExecutionStatus::Completed {
        return Ok(());
    }
    run.status = ExecutionStatus::Completed;
    run.current.clear();
    push_event(
        run,
        ExecutionEvent::RunCompleted {
            run: run.id,
            steps: run.steps,
        },
    )
}

fn mark_completed(run: &mut ExecutionState, node: NodeId) {
    if !run.completed.contains(&node) {
        run.completed.push(node);
    }
}

fn extend_unique(
    plan: &ExecutionPlan,
    frontier: &mut Vec<NodeId>,
    targets: Vec<NodeId>,
) -> Result<(), WorkflowError> {
    for target in targets {
        if !plan.contains(target) {
            return Err(WorkflowError::UnknownNode { node: target });
        }
        if !frontier.contains(&target) {
            frontier.push(target);
        }
    }
    Ok(())
}

fn record_node_failure(
    run: &mut ExecutionState,
    node: NodeId,
    error: &WorkflowError,
) -> Result<(), WorkflowError> {
    let (code, message) = match error {
        WorkflowError::NodeFailed { code, message, .. } => (code.clone(), message.clone()),
        other => (other.code().to_string(), other.to_string()),
    };
    push_event(
        run,
        ExecutionEvent::NodeFailed {
            run: run.id,
            node,
            code,
            message,
        },
    )?;
    run.status = ExecutionStatus::Failed;
    Ok(())
}
