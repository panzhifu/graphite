use std::collections::BTreeMap;

use pg_model::{KindId, NodeId};
use serde_json::{Value, json};

use crate::{
    error::WorkflowError,
    model::{NodeOutcome, WorkflowNode},
};

pub const WORKFLOW_START_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0001;
pub const WORKFLOW_INFO_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0010;
pub const WORKFLOW_CONDITION_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0011;
pub const WORKFLOW_END_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0012;
pub const WORKFLOW_LLM_STEP_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0020;
pub const WORKFLOW_TOOL_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0021;
pub const WORKFLOW_SUBGRAPH_KIND: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0022;

pub const WORKFLOW_CONDITION_KEY: &str = "graphite.workflow.condition_key";
pub const WORKFLOW_TRUE_NEXT_KEY: &str = "graphite.workflow.true_next";
pub const WORKFLOW_FALSE_NEXT_KEY: &str = "graphite.workflow.false_next";
pub const WORKFLOW_BRANCH_KEY: &str = "graphite.workflow.branch";
pub const WORKFLOW_PROMPT_KEY: &str = "graphite.workflow.prompt";
pub const WORKFLOW_TOOL_NAME_KEY: &str = "graphite.workflow.tool";
pub const WORKFLOW_ARGUMENTS_KEY: &str = "graphite.workflow.arguments";
pub const WORKFLOW_OUTPUT_KEY: &str = "graphite.workflow.output_key";
pub const WORKFLOW_ENTRY_KEY: &str = "graphite.workflow.entry";
pub const WORKFLOW_MAX_DEPTH_KEY: &str = "graphite.workflow.max_depth";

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
        registry.executors.push(Box::new(InfoExecutor));
        registry.executors.push(Box::new(ConditionExecutor));
        registry.executors.push(Box::new(EndExecutor));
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

/// Display / annotation node that passes execution forward.
pub struct InfoExecutor;

impl NodeExecutor for InfoExecutor {
    fn id(&self) -> &str {
        "workflow.info"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(WORKFLOW_INFO_KIND)]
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
                output: json!({"info": ctx.node.id.to_string()}),
            })
        } else {
            Ok(NodeOutcome::Continue {
                output: json!({"info": ctx.node.id.to_string()}),
                next,
            })
        }
    }
}

/// Branch on a boolean-like value in `variables` or `state`.
///
/// The condition key comes from `WORKFLOW_CONDITION_KEY` and defaults to
/// `"condition"`. The branch target is selected from `WORKFLOW_TRUE_NEXT_KEY`
/// / `WORKFLOW_FALSE_NEXT_KEY`, or from outgoing edges marked with
/// `WORKFLOW_BRANCH_KEY = "true" | "false"`.
pub struct ConditionExecutor;

impl NodeExecutor for ConditionExecutor {
    fn id(&self) -> &str {
        "workflow.condition"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(WORKFLOW_CONDITION_KIND)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        let key = attr_str(&ctx.node.attributes, WORKFLOW_CONDITION_KEY)
            .unwrap_or_else(|| "condition".into());
        let value = ctx
            .variables
            .get(&key)
            .or_else(|| ctx.state.get(&key))
            .cloned()
            .unwrap_or(Value::Null);
        let truthy = json_truthy(&value);
        let branch = if truthy { "true" } else { "false" };
        let target = branch_target(ctx, branch, truthy)?;
        Ok(NodeOutcome::Branch {
            branch: branch.into(),
            target,
            output: value,
        })
    }
}

/// Terminal node that finishes the run with current workflow state.
pub struct EndExecutor;

impl NodeExecutor for EndExecutor {
    fn id(&self) -> &str {
        "workflow.end"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(WORKFLOW_END_KIND)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        Ok(NodeOutcome::Finish {
            output: ctx.state.clone(),
        })
    }
}

fn attr_str(attributes: &pg_model::Attributes, key: &str) -> Option<String> {
    attributes
        .get(key)
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

fn parse_target(
    attributes: &pg_model::Attributes,
    key: &str,
) -> Option<Result<NodeId, WorkflowError>> {
    attr_str(attributes, key).map(|value| {
        NodeId::parse(&value).map_err(|_| WorkflowError::InvalidRequest {
            reason: format!("invalid node id in {key}: {value}"),
        })
    })
}

fn branch_target(
    ctx: &NodeExecutionContext<'_>,
    branch: &str,
    truthy: bool,
) -> Result<NodeId, WorkflowError> {
    let key = if truthy {
        WORKFLOW_TRUE_NEXT_KEY
    } else {
        WORKFLOW_FALSE_NEXT_KEY
    };
    if let Some(target) = parse_target(&ctx.node.attributes, key) {
        return target;
    }
    if let Some(edge) = ctx.node.outgoing.iter().find(|edge| {
        !edge.hidden
            && edge
                .attributes
                .get(WORKFLOW_BRANCH_KEY)
                .and_then(|value| value.as_str())
                == Some(branch)
    }) {
        return Ok(edge.target);
    }
    let visible = ctx
        .node
        .outgoing
        .iter()
        .filter(|edge| !edge.hidden)
        .collect::<Vec<_>>();
    if visible.len() == 1 {
        return Ok(visible[0].target);
    }
    Err(WorkflowError::InvalidRequest {
        reason: format!("condition node has no {branch} target"),
    })
}

fn json_truthy(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::Number(value) => {
            value.as_i64().unwrap_or(0) != 0 || value.as_f64().unwrap_or(0.0) != 0.0
        }
        Value::String(value) => {
            let value = value.trim().to_ascii_lowercase();
            !value.is_empty() && !matches!(value.as_str(), "false" | "0" | "no" | "off")
        }
        _ => false,
    }
}
