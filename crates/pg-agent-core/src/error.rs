use thiserror::Error;

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("unknown tool: {0}")]
    UnknownTool(String),

    #[error("tool `{name}` failed: {message}")]
    ToolFailed { name: String, message: String },

    #[error("max steps exceeded: {0}")]
    MaxStepsExceeded(usize),

    #[error("invalid session event: {0}")]
    InvalidEvent(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("missing DeepSeek API key")]
    MissingApiKey,

    #[error("HTTP error: {0}")]
    Http(String),

    #[error("delegation depth limit exceeded: {0}")]
    DelegationLimitExceeded(usize),
}

pub type AgentResult<T> = Result<T, AgentError>;
