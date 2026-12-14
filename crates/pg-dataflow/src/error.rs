//! Errors raised while transferring and executing node dataflow.

use std::fmt;

use pg_model::{KindId, NodeId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionError {
    /// The graph contains a cycle; no deterministic execution order exists.
    Cycle(Vec<NodeId>),
    /// An edge or executor referenced a node that is not in the document.
    UnknownNode(NodeId),
    /// An executor rejected its inputs.
    ExecutorFailed {
        node: NodeId,
        kind: KindId,
        reason: String,
    },
    /// Two executors claimed the same node kind.
    DuplicateExecutor(KindId),
    /// Strict mode found a kind without a registered executor.
    MissingExecutor(KindId),
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cycle(nodes) => write!(f, "dataflow cycle involving {} nodes", nodes.len()),
            Self::UnknownNode(id) => write!(f, "unknown node {id}"),
            Self::ExecutorFailed { node, kind, reason } => {
                write!(f, "executor for {kind} failed on {node}: {reason}")
            }
            Self::DuplicateExecutor(kind) => write!(f, "duplicate executor for {kind}"),
            Self::MissingExecutor(kind) => write!(f, "no executor registered for {kind}"),
        }
    }
}

impl std::error::Error for ExecutionError {}
