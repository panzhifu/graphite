//! Agent tools for the optional graph workflow runtime.

use super::runtime::{Current, Event};
use async_channel::Sender;
use pg_agent_canvas_host::{CanvasContext, CanvasToolkit};
use pg_agent_core::{AgentError, AgentResult, AgentStreamEvent, ToolRisk};
use pg_model::NodeId;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use pg_workflow::{ExecutionBudget, ExecutionRequest, WorkflowHost};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) fn register_workflow_tools(tools: &mut CanvasToolkit, current: Current) {
    tools.register(WorkflowStartTool(current.clone()));
    tools.register(WorkflowStatusTool(current.clone()));
    tools.register(WorkflowEventsTool(current.clone()));
    tools.register(WorkflowStepTool(current.clone()));
    tools.register(WorkflowRunTool(current.clone()));
    tools.register(WorkflowCancelTool(current));
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowStartArgs {
    #[schemars(description = "entry node uuid")]
    pub entry: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "optional initial workflow state")]
    pub initial_state: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "optional step budget")]
    pub max_steps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "optional event budget")]
    pub max_events: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRunIdArgs {
    pub run_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowEventsArgs {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "event index to start from")]
    pub since: Option<u64>,
}

fn run_id_arg(
    run_id: &str,
    host: &WorkflowHost,
    document: pg_model::DocumentId,
) -> AgentResult<String> {
    let id = run_id.trim();
    if id.is_empty() {
        return Err(AgentError::InvalidArguments(
            "workflow tool requires run_id".into(),
        ));
    }
    if !host
        .status(id)
        .is_ok_and(|state| state.document == document)
    {
        return Err(AgentError::Cancelled);
    }
    Ok(id.to_string())
}

fn emit_events(
    events: &Sender<Event>,
    run_id: &str,
    since: usize,
    host: &WorkflowHost,
) -> AgentResult<usize> {
    let batch = host
        .events(run_id, since)
        .map_err(|error| AgentError::ToolFailed {
            name: "workflow.events".into(),
            message: error.to_string(),
        })?;
    let count = batch.len();
    for event in batch {
        let value = serde_json::to_value(event).map_err(|error| AgentError::ToolFailed {
            name: "workflow.events".into(),
            message: error.to_string(),
        })?;
        events
            .send_blocking(Event::Stream(AgentStreamEvent::WorkflowEvent {
                run_id: run_id.to_string(),
                event: value,
            }))
            .map_err(|_| AgentError::ToolFailed {
                name: "workflow.events".into(),
                message: "workflow event channel closed".into(),
            })?;
    }
    Ok(count)
}

struct WorkflowStartTool(Current);

impl Tool<CanvasContext> for WorkflowStartTool {
    type Args = WorkflowStartArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "workflow.start"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Start a workflow from a node in the current canvas.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: WorkflowStartArgs,
    ) -> AgentResult<ToolOutput> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let entry = NodeId::parse(args.entry.trim())
            .map_err(|_| AgentError::InvalidArguments("invalid entry node id".into()))?;
        let max_steps = args
            .max_steps
            .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
            .unwrap_or(256);
        let max_events = args
            .max_events
            .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
            .unwrap_or(4096);
        let initial_state = args.initial_state.unwrap_or(Value::Null);
        let run_id = host
            .start(
                ctx.document(),
                ExecutionRequest {
                    entry,
                    initial_state,
                    budget: ExecutionBudget::new(max_steps, max_events),
                },
            )
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.start".into(),
                message: error.to_string(),
            })?;
        let id = run_id.to_string();
        emit_events(&run.events, &id, 0, host)?;
        let status = host.status(&id).map_err(|error| AgentError::ToolFailed {
            name: "workflow.start".into(),
            message: error.to_string(),
        })?;
        Ok(ToolOutput::Text(
            json!({"run_id": id, "status": status.status}).to_string(),
        ))
    }
}

struct WorkflowStatusTool(Current);

impl Tool<CanvasContext> for WorkflowStatusTool {
    type Args = WorkflowRunIdArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "workflow.status"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Read the current state of a workflow run.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: WorkflowRunIdArgs,
    ) -> AgentResult<ToolOutput> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(&args.run_id, host, run.document)?;
        let status = host
            .status(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.status".into(),
                message: error.to_string(),
            })?;
        serde_json::to_string(&status)
            .map(ToolOutput::Text)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.status".into(),
                message: error.to_string(),
            })
    }
}

struct WorkflowEventsTool(Current);

impl Tool<CanvasContext> for WorkflowEventsTool {
    type Args = WorkflowEventsArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "workflow.events"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Read workflow events after a zero-based index.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: WorkflowEventsArgs,
    ) -> AgentResult<ToolOutput> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(&args.run_id, host, run.document)?;
        let since = args
            .since
            .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
            .unwrap_or(0);
        let count = emit_events(&run.events, &run_id, since, host)?;
        Ok(ToolOutput::Text(json!({"emitted": count}).to_string()))
    }
}

struct WorkflowStepTool(Current);

impl Tool<CanvasContext> for WorkflowStepTool {
    type Args = WorkflowRunIdArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "workflow.step"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Advance a workflow run by one step.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: WorkflowRunIdArgs,
    ) -> AgentResult<ToolOutput> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(&args.run_id, host, run.document)?;
        let before = host
            .status(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.step".into(),
                message: error.to_string(),
            })?
            .events
            .len();
        let outcome = host.step(&run_id).map_err(|error| AgentError::ToolFailed {
            name: "workflow.step".into(),
            message: error.to_string(),
        })?;
        emit_events(&run.events, &run_id, before, host)?;
        Ok(ToolOutput::Text(
            json!({"outcome": format!("{outcome:?}")}).to_string(),
        ))
    }
}

struct WorkflowRunTool(Current);

impl Tool<CanvasContext> for WorkflowRunTool {
    type Args = WorkflowRunIdArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "workflow.run"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Run a workflow until it completes, waits or is cancelled.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: WorkflowRunIdArgs,
    ) -> AgentResult<ToolOutput> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(&args.run_id, host, run.document)?;
        let before = host
            .status(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.run".into(),
                message: error.to_string(),
            })?
            .events
            .len();
        let outcome = host
            .run_to_completion(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.run".into(),
                message: error.to_string(),
            })?;
        emit_events(&run.events, &run_id, before, host)?;
        Ok(ToolOutput::Text(
            json!({"outcome": format!("{outcome:?}")}).to_string(),
        ))
    }
}

struct WorkflowCancelTool(Current);

impl Tool<CanvasContext> for WorkflowCancelTool {
    type Args = WorkflowRunIdArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        "workflow.cancel"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Cancel a workflow run.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: WorkflowRunIdArgs,
    ) -> AgentResult<ToolOutput> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(&args.run_id, host, run.document)?;
        let before = host
            .status(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.cancel".into(),
                message: error.to_string(),
            })?
            .events
            .len();
        host.cancel(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.cancel".into(),
                message: error.to_string(),
            })?;
        emit_events(&run.events, &run_id, before, host)?;
        Ok(ToolOutput::Text(
            json!({"cancelled": true, "run_id": run_id}).to_string(),
        ))
    }
}
