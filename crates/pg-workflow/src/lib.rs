//! Deterministic graph workflow runtime.
//!
//! This crate executes a read-only graph snapshot. It never mutates the
//! document and never depends on GPUI; results are exposed as run state and
//! events so a host can decide what to commit through `CommandEngine`.

pub mod error;
pub mod executor;
pub mod model;
pub mod plan;
pub mod runtime;

pub use error::WorkflowError;
pub use executor::{
    NodeExecutionContext, NodeExecutor, NodeExecutorRegistry, StartExecutor, WORKFLOW_START_KIND,
};
pub use model::{
    ExecutionBudget, ExecutionEvent, ExecutionRequest, ExecutionState, ExecutionStatus,
    NodeOutcome, RunId, StepOutcome, WORKFLOW_SCHEMA_VERSION, WorkflowNode, WorkflowSession,
};
pub use plan::ExecutionPlan;
pub use runtime::WorkflowRuntime;
