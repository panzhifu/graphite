//! Shared error types for the ProGraph workspace.

use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("{0}")]
    Other(String),
}

impl AppError {
    pub fn config(message: impl Into<String>) -> Self {
        Self::Config(message.into())
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::Storage(message.into())
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }
}

impl From<String> for AppError {
    fn from(value: String) -> Self {
        Self::Other(value)
    }
}

impl From<&str> for AppError {
    fn from(value: &str) -> Self {
        Self::Other(value.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_error_has_readable_message() {
        let error = AppError::config("invalid key");

        assert_eq!(error.to_string(), "configuration error: invalid key");
    }

    #[test]
    fn io_error_is_wrapped() {
        let error = AppError::from(io::Error::new(io::ErrorKind::NotFound, "missing"));

        assert!(matches!(error, AppError::Io(_)));
        assert!(error.to_string().contains("missing"));
    }
}
