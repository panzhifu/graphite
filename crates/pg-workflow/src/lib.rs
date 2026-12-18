//! Deterministic graph workflow runtime.
//!
//! This crate executes a read-only graph snapshot. It never mutates the
//! document and never depends on GPUI; results are exposed as run state and
//! events so a host can decide what to commit through `CommandEngine`.

pub mod cancellation;
pub mod error;
pub mod executor;
pub mod host;
pub mod model;
pub mod plan;
pub mod runtime;

pub use cancellation::WorkflowCancellation;
pub use error::WorkflowError;
pub use executor::{
    ConditionExecutor, EndExecutor, InfoExecutor, NodeExecutionContext, NodeExecutor,
    NodeExecutorRegistry, StartExecutor, WORKFLOW_ARGUMENTS_KEY, WORKFLOW_BRANCH_KEY,
    WORKFLOW_CONDITION_KEY, WORKFLOW_CONDITION_KIND, WORKFLOW_END_KIND, WORKFLOW_ENTRY_KEY,
    WORKFLOW_FALSE_NEXT_KEY, WORKFLOW_INFO_KIND, WORKFLOW_LLM_STEP_KIND, WORKFLOW_MAX_DEPTH_KEY,
    WORKFLOW_OUTPUT_KEY, WORKFLOW_PROMPT_KEY, WORKFLOW_START_KIND, WORKFLOW_SUBGRAPH_KIND,
    WORKFLOW_TOOL_KIND, WORKFLOW_TOOL_NAME_KEY, WORKFLOW_TRUE_NEXT_KEY,
};
pub use host::WorkflowHost;
pub use model::{
    ExecutionBudget, ExecutionEvent, ExecutionRequest, ExecutionState, ExecutionStatus,
    NodeOutcome, RunId, StepOutcome, WORKFLOW_SCHEMA_VERSION, WorkflowNode, WorkflowSession,
};
pub use plan::ExecutionPlan;
pub use runtime::WorkflowRuntime;
