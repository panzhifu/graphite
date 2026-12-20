use std::collections::BTreeMap;

use pg_error::{AppError, ErrorCode, StructuredError};
use thiserror::Error;

use crate::port::PortError;

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("unknown tool: {0}")]
    UnknownTool(String),

    #[error("tool `{name}` failed: {message}")]
    ToolFailed { name: String, message: String },

    #[error("invalid arguments: {0}")]
    InvalidArguments(String),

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

    #[error("stream error: {0}")]
    Stream(String),

    #[error("canvas port error: {0}")]
    Port(#[from] PortError),

    #[error("delegation depth limit exceeded: {0}")]
    DelegationLimitExceeded(usize),

    #[error("task cancelled")]
    Cancelled,
}

pub type AgentResult<T> = Result<T, AgentError>;

impl StructuredError for AgentError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Http(_) => ErrorCode::AgentHttpError,
            Self::Stream(_) => ErrorCode::AgentStreamError,
            Self::MissingApiKey => ErrorCode::InvalidCredential,
            Self::UnknownTool(_) | Self::InvalidArguments(_) => ErrorCode::InvalidArgument,
            Self::ToolFailed { .. } | Self::Port(_) | Self::Cancelled => ErrorCode::CommandRejected,
            Self::MaxStepsExceeded(_)
            | Self::InvalidEvent(_)
            | Self::Io(_)
            | Self::Json(_)
            | Self::DelegationLimitExceeded(_) => ErrorCode::Internal,
        }
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::UnknownTool(name) => {
                fields.insert("tool".into(), name.clone());
            }
            Self::ToolFailed { name, .. } => {
                fields.insert("tool".into(), name.clone());
            }
            Self::MaxStepsExceeded(steps) => {
                fields.insert("max_steps".into(), steps.to_string());
            }
            Self::Http(status) => {
                fields.insert("http".into(), status.clone());
            }
            Self::MissingApiKey => {
                fields.insert("credential".into(), "api_key".into());
            }
            Self::Stream(_) | Self::InvalidArguments(_) | Self::InvalidEvent(_) => {}
            Self::Io(_) | Self::Json(_) => {}
            Self::Port(_) | Self::Cancelled => {}
            Self::DelegationLimitExceeded(limit) => {
                fields.insert("limit".into(), limit.to_string());
            }
        }
        fields
    }
}

impl From<AgentError> for AppError {
    fn from(error: AgentError) -> Self {
        AppError::from_structured(error)
    }
}
