//! Agent tools for the optional graph workflow runtime.

use super::runtime::{Current, Event};
use async_channel::Sender;
use pg_agent_canvas_host::{CanvasContext, CanvasToolkit};
use pg_agent_core::{AgentError, AgentResult, AgentStreamEvent, ToolRisk, ToolSpec};
use pg_model::NodeId;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use pg_workflow::{ExecutionBudget, ExecutionRequest, WorkflowHost};
use serde_json::{Value, json};

pub(super) fn register_workflow_tools(tools: &mut CanvasToolkit, current: Current) {
    tools.register(WorkflowStartTool(current.clone()));
    tools.register(WorkflowStatusTool(current.clone()));
    tools.register(WorkflowEventsTool(current.clone()));
    tools.register(WorkflowStepTool(current.clone()));
    tools.register(WorkflowRunTool(current.clone()));
    tools.register(WorkflowCancelTool(current));
}

fn spec(
    name: &str,
    description: &str,
    risk: ToolRisk,
    properties: Value,
    required: &[&str],
) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        parameters: json!({
            "type": "object",
            "properties": properties,
            "required": required,
        }),
        risk,
    }
}

fn run_id_arg(
    arguments: &Value,
    host: &WorkflowHost,
    document: pg_model::DocumentId,
) -> AgentResult<String> {
    let id = arguments
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AgentError::InvalidArguments("workflow tool requires run_id".into()))?;
    if !host
        .status(&id)
        .is_ok_and(|state| state.document == document)
    {
        return Err(AgentError::Cancelled);
    }
    Ok(id)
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
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "workflow.start",
            "Start a workflow from a node in the current canvas.",
            ToolRisk::Write,
            json!({
                "entry": {"type": "string", "description": "entry node uuid"},
                "initial_state": {"type": "object", "description": "optional initial workflow state"},
                "max_steps": {"type": "integer", "description": "optional step budget"},
                "max_events": {"type": "integer", "description": "optional event budget"}
            }),
            &["entry"],
        )
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let entry = arguments
            .get("entry")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentError::InvalidArguments("workflow.start requires entry".into()))
            .and_then(|value| {
                NodeId::parse(value)
                    .map_err(|_| AgentError::InvalidArguments("invalid entry node id".into()))
            })?;
        let max_steps = arguments
            .get("max_steps")
            .and_then(Value::as_u64)
            .unwrap_or(256) as usize;
        let max_events = arguments
            .get("max_events")
            .and_then(Value::as_u64)
            .unwrap_or(4096) as usize;
        let initial_state = arguments
            .get("initial_state")
            .cloned()
            .unwrap_or(Value::Null);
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
        Ok(json!({"run_id": id, "status": status.status}).to_string())
    }
}

struct WorkflowStatusTool(Current);

impl Tool<CanvasContext> for WorkflowStatusTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "workflow.status",
            "Read the current state of a workflow run.",
            ToolRisk::ReadOnly,
            json!({"run_id": {"type": "string"}}),
            &["run_id"],
        )
    }

    fn execute(
        &self,
        _ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(arguments, host, run.document)?;
        let status = host
            .status(&run_id)
            .map_err(|error| AgentError::ToolFailed {
                name: "workflow.status".into(),
                message: error.to_string(),
            })?;
        serde_json::to_string(&status).map_err(|error| AgentError::ToolFailed {
            name: "workflow.status".into(),
            message: error.to_string(),
        })
    }
}

struct WorkflowEventsTool(Current);

impl Tool<CanvasContext> for WorkflowEventsTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "workflow.events",
            "Read workflow events after a zero-based index.",
            ToolRisk::ReadOnly,
            json!({
                "run_id": {"type": "string"},
                "since": {"type": "integer", "description": "event index to start from"}
            }),
            &["run_id"],
        )
    }

    fn execute(
        &self,
        _ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(arguments, host, run.document)?;
        let since = arguments.get("since").and_then(Value::as_u64).unwrap_or(0) as usize;
        let count = emit_events(&run.events, &run_id, since, host)?;
        Ok(json!({"emitted": count}).to_string())
    }
}

struct WorkflowStepTool(Current);

impl Tool<CanvasContext> for WorkflowStepTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "workflow.step",
            "Advance a workflow run by one step.",
            ToolRisk::Write,
            json!({"run_id": {"type": "string"}}),
            &["run_id"],
        )
    }

    fn execute(
        &self,
        _ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(arguments, host, run.document)?;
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
        Ok(json!({"outcome": format!("{outcome:?}")}).to_string())
    }
}

struct WorkflowRunTool(Current);

impl Tool<CanvasContext> for WorkflowRunTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "workflow.run",
            "Run a workflow until it completes, waits or is cancelled.",
            ToolRisk::Write,
            json!({"run_id": {"type": "string"}}),
            &["run_id"],
        )
    }

    fn execute(
        &self,
        _ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(arguments, host, run.document)?;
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
        Ok(json!({"outcome": format!("{outcome:?}")}).to_string())
    }
}

struct WorkflowCancelTool(Current);

impl Tool<CanvasContext> for WorkflowCancelTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("workflow.run").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "workflow.cancel",
            "Cancel a workflow run.",
            ToolRisk::Write,
            json!({"run_id": {"type": "string"}}),
            &["run_id"],
        )
    }

    fn execute(
        &self,
        _ctx: &mut CanvasContext,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let run = self.0.get().ok_or(AgentError::Cancelled)?;
        let host = run.workflow_host.as_deref().ok_or(AgentError::Cancelled)?;
        let run_id = run_id_arg(arguments, host, run.document)?;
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
        Ok(json!({"cancelled": true, "run_id": run_id}).to_string())
    }
}
