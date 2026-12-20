use std::collections::BTreeMap;

use pg_error::{AppError, ErrorCode, StructuredError};
use pg_model::{KindId, NodeId};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkflowError {
    #[error("workflow node not found: {node}")]
    UnknownNode { node: NodeId },

    #[error("no executor registered for node {node} of kind {kind}")]
    ExecutorNotFound { node: NodeId, kind: KindId },

    #[error("duplicate workflow executor id: {id}")]
    DuplicateExecutor { id: String },

    #[error("kind {kind} already has a workflow executor")]
    KindAlreadyHandled { kind: KindId },

    #[error("invalid workflow request: {reason}")]
    InvalidRequest { reason: String },

    #[error("workflow budget exceeded: {limit}")]
    BudgetExceeded { limit: usize },

    #[error("workflow run not found: {run}")]
    UnknownRun { run: super::model::RunId },

    #[error("workflow run cancelled: {run}")]
    Cancelled { run: super::model::RunId },

    #[error("run status {status:?} cannot execute a step")]
    RunNotRunnable {
        status: super::model::ExecutionStatus,
    },

    #[error("workflow node {node} failed: {code}: {message}")]
    NodeFailed {
        node: NodeId,
        code: String,
        message: String,
    },
}

impl StructuredError for WorkflowError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::UnknownNode { .. } => ErrorCode::UnknownNode,
            Self::ExecutorNotFound { .. } => ErrorCode::NodeTypeNotFound,
            Self::DuplicateExecutor { .. }
            | Self::KindAlreadyHandled { .. }
            | Self::InvalidRequest { .. }
            | Self::BudgetExceeded { .. }
            | Self::UnknownRun { .. }
            | Self::RunNotRunnable { .. } => ErrorCode::InvalidArgument,
            Self::Cancelled { .. } => ErrorCode::CommandRejected,
            Self::NodeFailed { .. } => ErrorCode::CommandRejected,
        }
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::UnknownNode { node } => {
                fields.insert("node".into(), node.to_string());
            }
            Self::ExecutorNotFound { node, kind } => {
                fields.insert("node".into(), node.to_string());
                fields.insert("kind".into(), kind.to_string());
            }
            Self::DuplicateExecutor { id } => {
                fields.insert("executor".into(), id.clone());
            }
            Self::KindAlreadyHandled { kind } => {
                fields.insert("kind".into(), kind.to_string());
            }
            Self::InvalidRequest { reason } => {
                fields.insert("reason".into(), reason.clone());
            }
            Self::BudgetExceeded { limit } => {
                fields.insert("limit".into(), limit.to_string());
            }
            Self::UnknownRun { run } => {
                fields.insert("run".into(), run.to_string());
            }
            Self::Cancelled { run } => {
                fields.insert("run".into(), run.to_string());
            }
            Self::RunNotRunnable { status } => {
                fields.insert("status".into(), format!("{status:?}"));
            }
            Self::NodeFailed {
                node,
                code,
                message,
            } => {
                fields.insert("node".into(), node.to_string());
                fields.insert("code".into(), code.clone());
                fields.insert("message".into(), message.clone());
            }
        }
        fields
    }
}

impl From<WorkflowError> for AppError {
    fn from(error: WorkflowError) -> Self {
        AppError::from_structured(error)
    }
}
