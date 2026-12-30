use std::collections::BTreeMap;

use pg_model::{Attributes, DocumentId, EdgeId, KindId, NodeId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const WORKFLOW_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RunId(Uuid);

impl RunId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    pub fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }

    pub fn parse(value: &str) -> Result<Self, crate::error::WorkflowError> {
        Uuid::parse_str(value)
            .map(Self)
            .map_err(|_| crate::error::WorkflowError::InvalidRequest {
                reason: format!("invalid run id: {value}"),
            })
    }

    pub fn get(self) -> Uuid {
        self.0
    }
}

impl Default for RunId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for RunId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionStatus {
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionBudget {
    max_steps: usize,
    max_events: usize,
}

impl Default for ExecutionBudget {
    fn default() -> Self {
        Self {
            max_steps: 256,
            max_events: 4096,
        }
    }
}

impl ExecutionBudget {
    pub fn new(max_steps: usize, max_events: usize) -> Self {
        Self {
            max_steps: max_steps.max(1),
            max_events: max_events.max(1),
        }
    }

    pub fn max_steps(self) -> usize {
        self.max_steps
    }

    pub fn max_events(self) -> usize {
        self.max_events
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionRequest {
    pub entry: NodeId,
    #[serde(default = "default_state")]
    pub initial_state: Value,
    #[serde(default)]
    pub budget: ExecutionBudget,
}

fn default_state() -> Value {
    Value::Null
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowEdge {
    pub id: EdgeId,
    pub kind: KindId,
    pub source: NodeId,
    pub target: NodeId,
    pub attributes: Attributes,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowNode {
    pub id: NodeId,
    pub kind: KindId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub attributes: Attributes,
    pub hidden: bool,
    pub locked: bool,
    pub outgoing: Vec<WorkflowEdge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionPlan {
    pub schema_version: u32,
    pub document: DocumentId,
    pub entry: NodeId,
    pub nodes: BTreeMap<u128, WorkflowNode>,
}

impl ExecutionPlan {
    pub fn node(&self, id: NodeId) -> Option<&WorkflowNode> {
        self.nodes.get(&id.get().as_u128())
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.node(id).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExecutionEvent {
    RunStarted {
        run: RunId,
        document: DocumentId,
        entry: NodeId,
    },
    NodeStarted {
        run: RunId,
        node: NodeId,
        kind: KindId,
    },
    NodeCompleted {
        run: RunId,
        node: NodeId,
        output: Value,
    },
    NodeWaiting {
        run: RunId,
        node: NodeId,
        reason: String,
    },
    NodeFailed {
        run: RunId,
        node: NodeId,
        code: String,
        message: String,
    },
    BranchTaken {
        run: RunId,
        node: NodeId,
        branch: String,
        target: NodeId,
    },
    RunCompleted {
        run: RunId,
        steps: usize,
    },
    RunCancelled {
        run: RunId,
        steps: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionState {
    pub schema_version: u32,
    pub id: RunId,
    pub document: DocumentId,
    pub entry: NodeId,
    pub status: ExecutionStatus,
    pub current: Vec<NodeId>,
    pub completed: Vec<NodeId>,
    pub state: Value,
    pub variables: BTreeMap<String, Value>,
    pub budget: ExecutionBudget,
    pub steps: usize,
    pub events: Vec<ExecutionEvent>,
}

impl ExecutionState {
    pub fn is_running(&self) -> bool {
        matches!(self.status, ExecutionStatus::Running)
    }

    pub fn is_waiting(&self) -> bool {
        matches!(self.status, ExecutionStatus::Waiting)
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self.status,
            ExecutionStatus::Completed | ExecutionStatus::Failed | ExecutionStatus::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowSession {
    pub run: ExecutionState,
    pub plan: ExecutionPlan,
}

impl WorkflowSession {
    pub fn to_journal_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_journal_json(text: &str) -> Result<Self, crate::error::WorkflowError> {
        let session: Self = serde_json::from_str(text).map_err(|error| {
            crate::error::WorkflowError::InvalidRequest {
                reason: format!("invalid workflow journal: {error}"),
            }
        })?;
        if session.run.schema_version != WORKFLOW_SCHEMA_VERSION
            || session.plan.schema_version != WORKFLOW_SCHEMA_VERSION
            || session.run.document != session.plan.document
            || !session.plan.contains(session.run.entry)
            || session.run.events.len() > session.run.budget.max_events()
            || session.run.steps > session.run.budget.max_steps().saturating_add(1)
        {
            return Err(crate::error::WorkflowError::InvalidRequest {
                reason: "workflow journal failed consistency validation".into(),
            });
        }
        Ok(session)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NodeOutcome {
    Continue {
        output: Value,
        #[serde(default)]
        next: Vec<NodeId>,
    },
    Branch {
        branch: String,
        target: NodeId,
        output: Value,
    },
    Wait {
        reason: String,
    },
    Finish {
        output: Value,
    },
    Fail {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepOutcome {
    Advanced,
    Waiting,
    Completed,
}
