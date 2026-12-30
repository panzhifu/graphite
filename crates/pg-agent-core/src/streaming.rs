use crate::interjection::{Interjection, InterjectionId};
use crate::loop_engine::{ModelResponse, TurnEndReason};
use pg_tool_api::ToolProgress;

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
    ToolProgress {
        name: String,
        progress: ToolProgress,
    },
    /// In-flight interjections reached a step boundary and joined the turn.
    InterjectionsDelivered {
        items: Vec<(InterjectionId, Interjection)>,
    },
    TurnEnd(TurnEndReason),
    WorkflowEvent {
        run_id: String,
        event: serde_json::Value,
    },
}
