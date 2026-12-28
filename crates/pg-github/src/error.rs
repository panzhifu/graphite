//! Structured errors from GitHub CLI calls and response parsing.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubError {
    InvalidRepository(String),
    InvalidReference(String),
    InvalidArgument(String),
    InvalidResponse(String),
    Command { command: String, message: String },
    Io(String),
}

impl fmt::Display for GitHubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRepository(message) => write!(f, "invalid GitHub repository: {message}"),
            Self::InvalidReference(message) => {
                write!(f, "invalid pull request reference: {message}")
            }
            Self::InvalidArgument(message) => write!(f, "invalid argument: {message}"),
            Self::InvalidResponse(message) => write!(f, "invalid GitHub response: {message}"),
            Self::Command { command, message } => {
                if message.trim().is_empty() {
                    write!(f, "GitHub CLI failed: {command}")
                } else {
                    write!(f, "GitHub CLI failed ({command}): {message}")
                }
            }
            Self::Io(message) => write!(f, "GitHub CLI error: {message}"),
        }
    }
}

impl std::error::Error for GitHubError {}
