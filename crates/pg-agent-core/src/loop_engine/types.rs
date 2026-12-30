//! Model request/response types and turn outcomes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Message;
use crate::session::SessionId;
use crate::tool::ToolSpec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerMessageInput {
    pub message_id: u64,
    pub sender_employee_id: String,
    pub sender_name: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Total prompt-side input tokens, including cached tokens.
    pub input_tokens: usize,
    pub output_tokens: usize,
    /// Prompt tokens served from provider cache (subset of `input_tokens`).
    #[serde(default)]
    pub cache_read_tokens: usize,
    /// Prompt tokens written to provider cache.
    #[serde(default)]
    pub cache_write_tokens: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelAction {
    Text(String),
    ToolCall { name: String, arguments: Value },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    #[default]
    Stop,
    ToolCalls,
    Length,
    ContentFilter,
    Other,
}

impl StopReason {
    pub fn from_openai(value: Option<&str>) -> Self {
        match value.unwrap_or_default() {
            "stop" | "" => Self::Stop,
            "tool_calls" | "function_call" => Self::ToolCalls,
            "length" => Self::Length,
            "content_filter" => Self::ContentFilter,
            _ => Self::Other,
        }
    }

    pub fn from_anthropic(value: Option<&str>) -> Self {
        match value.unwrap_or_default() {
            "end_turn" | "stop_sequence" | "" => Self::Stop,
            "tool_use" => Self::ToolCalls,
            "max_tokens" => Self::Length,
            "refusal" => Self::ContentFilter,
            _ => Self::Other,
        }
    }

    pub fn from_google(value: Option<&str>) -> Self {
        match value.unwrap_or_default() {
            "STOP" | "" => Self::Stop,
            "MAX_TOKENS" => Self::Length,
            "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" => Self::ContentFilter,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelResponse {
    pub actions: Vec<ModelAction>,
    pub usage: Option<TokenUsage>,
    pub stop_reason: StopReason,
}

impl ModelResponse {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            actions: vec![ModelAction::Text(text.into())],
            usage: None,
            stop_reason: StopReason::Stop,
        }
    }

    pub fn tool_call(name: impl Into<String>, arguments: Value) -> Self {
        Self {
            actions: vec![ModelAction::ToolCall {
                name: name.into(),
                arguments,
            }],
            usage: None,
            stop_reason: StopReason::ToolCalls,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Completed,
    MaxSteps,
    Cancelled,
    Stalled,
    Error,
    ContextOverflow,
}

/// Payload passed to turn lifecycle hooks before and after every turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnHookPayload {
    pub session_id: SessionId,
    pub model: String,
    pub message_count: usize,
}

/// Host hook for before_turn / after_turn lifecycle events.
pub trait TurnHook: Send + Sync {
    fn before_turn(&self, _payload: &TurnHookPayload) {}
    fn after_turn(&self, _payload: &TurnHookPayload, _outcome: &TurnEndReason) {}
}
