use crate::loop_engine::{ModelResponse, TurnEndReason};

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallDelta {
    pub index: usize,
    pub name: Option<String>,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelStreamEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCallDelta(ToolCallDelta),
    Done(ModelResponse),
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentStreamEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall {
        name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        name: String,
        ok: bool,
        output: String,
    },
    TurnEnd(TurnEndReason),
    WorkflowEvent {
        run_id: String,
        event: serde_json::Value,
    },
}
