use std::collections::BTreeMap;

use pg_model::KindId;
use serde_json::Value;

use crate::{
    error::WorkflowError,
    model::{NodeOutcome, WorkflowNode},
};

pub const WORKFLOW_START_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0001;

pub struct NodeExecutionContext<'a> {
    pub run_id: crate::model::RunId,
    pub node: &'a WorkflowNode,
    pub state: &'a mut Value,
    pub variables: &'a mut BTreeMap<String, Value>,
}

pub trait NodeExecutor: Send + Sync {
    fn id(&self) -> &str;
    fn kinds(&self) -> Vec<KindId>;
    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError>;
}

#[derive(Default)]
pub struct NodeExecutorRegistry {
    executors: Vec<Box<dyn NodeExecutor>>,
}

impl NodeExecutorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.executors.push(Box::new(StartExecutor));
        registry
    }

    pub fn register(&mut self, executor: Box<dyn NodeExecutor>) -> Result<(), WorkflowError> {
        let id = executor.id().to_string();
        let kinds = executor.kinds();
        if self.executors.iter().any(|item| item.id() == id) {
            return Err(WorkflowError::DuplicateExecutor { id });
        }
        for kind in &kinds {
            if self
                .executors
                .iter()
                .any(|item| item.kinds().contains(kind))
            {
                return Err(WorkflowError::KindAlreadyHandled { kind: *kind });
            }
        }
        self.executors.push(executor);
        Ok(())
    }

    pub fn executor_for(&self, kind: KindId) -> Option<&dyn NodeExecutor> {
        self.executors
            .iter()
            .find(|executor| executor.kinds().contains(&kind))
            .map(|executor| executor.as_ref())
    }

    pub fn len(&self) -> usize {
        self.executors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.executors.is_empty()
    }
}

pub struct StartExecutor;

impl NodeExecutor for StartExecutor {
    fn id(&self) -> &str {
        "workflow.start"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(WORKFLOW_START_KIND)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        let next = ctx
            .node
            .outgoing
            .iter()
            .filter(|edge| !edge.hidden)
            .map(|edge| edge.target)
            .collect::<Vec<_>>();
        if next.is_empty() {
            Ok(NodeOutcome::Finish {
                output: Value::Null,
            })
        } else {
            Ok(NodeOutcome::Continue {
                output: Value::Null,
                next,
            })
        }
    }
}
