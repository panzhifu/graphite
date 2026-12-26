//! Unified application error with stable codes, severity, structured fields
//! and a real source chain.
//!
//! This crate has no dependency on business crates. Each crate implements
//! [`StructuredError`] for its own error types and converts to `AppError`
//! locally, which keeps the dependency graph acyclic.

use std::{collections::BTreeMap, fmt};

mod diagnostic;

pub use diagnostic::is_diagnostic_field;

/// Result alias used by every fallible public API across the workspace.
pub type AppResult<T> = Result<T, AppError>;

/// Stable error codes, aligned with `docs/ERROR_HANDLING.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    ConfigParseFailed,
    ConfigReadFailed,
    ConfigWriteFailed,
    ProjectNotFound,
    ProjectVersionUnsupported,
    ProjectCorrupted,
    StorageIoError,
    NodeTypeNotFound,
    UnknownNode,
    UnknownEdge,
    PluginLoadFailed,
    PermissionDenied,
    CommandRejected,
    InvalidArgument,
    AgentHttpError,
    AgentStreamError,
    InvalidName,
    RequiredInput,
    InvalidCredential,
    CredentialFailed,
    InvalidShortcut,
    ClipboardEmpty,
    InvalidFile,
    StaleData,
    NoOpenCanvas,
    UpdateFailed,
    Internal,
}

impl ErrorCode {
    /// Every code, in declaration order. Useful for UI localization coverage.
    pub const ALL: [Self; 27] = [
        Self::ConfigParseFailed,
        Self::ConfigReadFailed,
        Self::ConfigWriteFailed,
        Self::ProjectNotFound,
        Self::ProjectVersionUnsupported,
        Self::ProjectCorrupted,
        Self::StorageIoError,
        Self::NodeTypeNotFound,
        Self::UnknownNode,
        Self::UnknownEdge,
        Self::PluginLoadFailed,
        Self::PermissionDenied,
        Self::CommandRejected,
        Self::InvalidArgument,
        Self::AgentHttpError,
        Self::AgentStreamError,
        Self::InvalidName,
        Self::RequiredInput,
        Self::InvalidCredential,
        Self::CredentialFailed,
        Self::InvalidShortcut,
        Self::ClipboardEmpty,
        Self::InvalidFile,
        Self::StaleData,
        Self::NoOpenCanvas,
        Self::UpdateFailed,
        Self::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ConfigParseFailed => "CONFIG_PARSE_FAILED",
            Self::ConfigReadFailed => "CONFIG_READ_FAILED",
            Self::ConfigWriteFailed => "CONFIG_WRITE_FAILED",
            Self::ProjectNotFound => "PROJECT_NOT_FOUND",
            Self::ProjectVersionUnsupported => "PROJECT_VERSION_UNSUPPORTED",
            Self::ProjectCorrupted => "PROJECT_CORRUPTED",
            Self::StorageIoError => "STORAGE_IO_ERROR",
            Self::NodeTypeNotFound => "NODE_TYPE_NOT_FOUND",
            Self::UnknownNode => "UNKNOWN_NODE",
            Self::UnknownEdge => "UNKNOWN_EDGE",
            Self::PluginLoadFailed => "PLUGIN_LOAD_FAILED",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::CommandRejected => "COMMAND_REJECTED",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::AgentHttpError => "AGENT_HTTP_ERROR",
            Self::AgentStreamError => "AGENT_STREAM_ERROR",
            Self::InvalidName => "INVALID_NAME",
            Self::RequiredInput => "REQUIRED_INPUT",
            Self::InvalidCredential => "INVALID_CREDENTIAL",
            Self::CredentialFailed => "CREDENTIAL_FAILED",
            Self::InvalidShortcut => "INVALID_SHORTCUT",
            Self::ClipboardEmpty => "CLIPBOARD_EMPTY",
            Self::InvalidFile => "INVALID_FILE",
            Self::StaleData => "STALE_DATA",
            Self::NoOpenCanvas => "NO_OPEN_CANVAS",
            Self::UpdateFailed => "UPDATE_FAILED",
            Self::Internal => "INTERNAL",
        }
    }

    pub fn default_severity(self) -> ErrorSeverity {
        match self {
            Self::ConfigParseFailed
            | Self::ConfigReadFailed
            | Self::ConfigWriteFailed
            | Self::ProjectNotFound
            | Self::ProjectVersionUnsupported
            | Self::ProjectCorrupted
            | Self::StorageIoError
            | Self::NodeTypeNotFound
            | Self::UnknownNode
            | Self::UnknownEdge
            | Self::PluginLoadFailed
            | Self::PermissionDenied
            | Self::CommandRejected
            | Self::InvalidArgument
            | Self::AgentHttpError
            | Self::AgentStreamError
            | Self::InvalidName
            | Self::RequiredInput
            | Self::InvalidCredential
            | Self::CredentialFailed
            | Self::InvalidShortcut
            | Self::ClipboardEmpty
            | Self::InvalidFile
            | Self::StaleData
            | Self::NoOpenCanvas
            | Self::UpdateFailed => ErrorSeverity::Error,
            Self::Internal => ErrorSeverity::Fatal,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorSeverity {
    Info,
    Warning,
    Error,
    Fatal,
}

impl fmt::Display for ErrorSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Info => "INFO",
            Self::Warning => "WARN",
            Self::Error => "ERROR",
            Self::Fatal => "FATAL",
        };
        f.write_str(name)
    }
}

/// Helper for downcasting structured trait objects.
pub trait AsAny {
    fn as_any(&self) -> &dyn std::any::Any;
}

impl<T: std::any::Any> AsAny for T {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A native error that can describe itself structurally.
///
/// Implementors use an exhaustive `match` with no `_` arm: adding a new error
/// variant makes the implementation fail to compile until its fields are
/// handled. That is the compile-time guarantee against forgotten fields.
pub trait StructuredError: std::error::Error + Send + Sync + AsAny {
    fn code(&self) -> ErrorCode;
    fn fields(&self) -> BTreeMap<String, String>;
}

#[derive(Debug)]
pub struct AppError {
    pub code: ErrorCode,
    pub severity: ErrorSeverity,
    pub message: String,
    pub fields: BTreeMap<String, String>,
    source: Option<Box<dyn StructuredError>>,
    context: Vec<String>,
}

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let severity = code.default_severity();
        Self {
            code,
            severity,
            message: message.into(),
            fields: BTreeMap::new(),
            source: None,
            context: Vec::new(),
        }
    }

    /// Construct an internal error that only fails the current operation
    /// (e.g. serialization failed) without escalating to `Fatal`.
    pub fn operation_failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message).with_severity(ErrorSeverity::Error)
    }

    /// Wrap a structured native error: keeps the real object as `source` and
    /// copies its fields into this error's flat field map.
    pub fn from_structured(error: impl StructuredError + 'static) -> Self {
        let code = error.code();
        let fields = error.fields();
        let message = error.to_string();
        Self {
            code,
            severity: code.default_severity(),
            message,
            fields,
            source: Some(Box::new(error)),
            context: Vec::new(),
        }
    }

    pub fn with_severity(mut self, severity: ErrorSeverity) -> Self {
        self.severity = severity;
        self
    }

    /// Attach a plain error source (e.g. `std::io::Error`).
    pub fn with_source<E>(mut self, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        // Plain errors are displayed in the chain but cannot answer fields;
        // store them through a small adapter.
        self.source = Some(Box::new(PlainError(source)));
        self
    }

    pub fn with_field(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.insert(key.into(), value.into());
        self
    }

    /// Add a context layer; contexts are displayed outermost first.
    pub fn context(mut self, message: impl Into<String>) -> Self {
        self.context.push(message.into());
        self
    }

    pub fn contexts(&self) -> &[String] {
        &self.context
    }

    /// Downcast the source back to its concrete structured error type.
    pub fn downcast_source<T: StructuredError + 'static>(&self) -> Option<&T> {
        self.source
            .as_ref()
            .and_then(|source| (**source).as_any().downcast_ref::<T>())
    }

    /// Top-level to root cause.
    pub fn chain(&self) -> Vec<String> {
        let mut result = Vec::new();
        for layer in self.context.iter().rev() {
            result.push(layer.clone());
        }
        result.push(self.message.clone());
        let mut current: Option<&(dyn std::error::Error + 'static)> = self
            .source
            .as_ref()
            .map(|source| -> &(dyn std::error::Error + 'static) { source.as_ref() });
        while let Some(error) = current {
            let text = error.to_string();
            // `from_structured` keeps the error object as `source` while its
            // own message becomes `AppError.message`; suppress that duplicate.
            if result.last() != Some(&text) {
                result.push(text);
            }
            current = error.source();
        }
        result
    }
}

struct PlainError<E>(E);

impl<E: fmt::Display> fmt::Display for PlainError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<E: fmt::Debug> fmt::Debug for PlainError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

impl<E: std::error::Error + Send + Sync> std::error::Error for PlainError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

impl<E: std::error::Error + Send + Sync + 'static> StructuredError for PlainError<E> {
    fn code(&self) -> ErrorCode {
        ErrorCode::Internal
    }

    fn fields(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        for layer in self.context.iter().rev() {
            write!(f, " (context: {layer})")?;
        }
        if let Some(source) = &self.source {
            write!(f, " (caused by: {source})")?;
        }
        Ok(())
    }
}

impl std::error::Error for AppError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source.as_ref() as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct SampleError {
        detail: String,
    }

    impl fmt::Display for SampleError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "sample: {}", self.detail)
        }
    }

    impl std::error::Error for SampleError {}

    impl StructuredError for SampleError {
        fn code(&self) -> ErrorCode {
            ErrorCode::InvalidArgument
        }

        fn fields(&self) -> BTreeMap<String, String> {
            let mut fields = BTreeMap::new();
            fields.insert("detail".to_string(), self.detail.clone());
            fields
        }
    }

    #[test]
    fn from_structured_keeps_source_and_fields() {
        let error = AppError::from_structured(SampleError {
            detail: "bad input".into(),
        })
        .context("parsing request");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert_eq!(
            error.fields.get("detail").map(String::as_str),
            Some("bad input")
        );
        let chain = error.chain();
        assert_eq!(chain[0], "parsing request");
        assert_eq!(chain[1], "sample: bad input");
        assert!(error.downcast_source::<SampleError>().is_some());
    }

    #[test]
    fn plain_source_chain_and_fields() {
        let error = AppError::new(ErrorCode::StorageIoError, "save failed")
            .with_source(std::io::Error::other("disk full"))
            .with_field("path", "graphite.log");
        assert_eq!(error.chain()[0], "save failed");
        assert_eq!(error.chain()[1], "disk full");
        assert_eq!(
            error.fields.get("path").map(String::as_str),
            Some("graphite.log")
        );
    }

    #[test]
    fn every_code_has_stable_string_and_severity() {
        let codes = [
            ErrorCode::ConfigParseFailed,
            ErrorCode::ConfigReadFailed,
            ErrorCode::ConfigWriteFailed,
            ErrorCode::ProjectNotFound,
            ErrorCode::ProjectVersionUnsupported,
            ErrorCode::ProjectCorrupted,
            ErrorCode::StorageIoError,
            ErrorCode::NodeTypeNotFound,
            ErrorCode::UnknownNode,
            ErrorCode::UnknownEdge,
            ErrorCode::PluginLoadFailed,
            ErrorCode::PermissionDenied,
            ErrorCode::CommandRejected,
            ErrorCode::InvalidArgument,
            ErrorCode::AgentHttpError,
            ErrorCode::AgentStreamError,
            ErrorCode::InvalidName,
            ErrorCode::RequiredInput,
            ErrorCode::InvalidCredential,
            ErrorCode::CredentialFailed,
            ErrorCode::InvalidShortcut,
            ErrorCode::ClipboardEmpty,
            ErrorCode::InvalidFile,
            ErrorCode::StaleData,
            ErrorCode::NoOpenCanvas,
            ErrorCode::UpdateFailed,
            ErrorCode::Internal,
        ];
        for code in codes {
            assert!(!code.as_str().is_empty());
            assert_eq!(
                code.default_severity() == ErrorSeverity::Fatal,
                code == ErrorCode::Internal
            );
        }
    }

    #[test]
    fn severity_override() {
        let error =
            AppError::new(ErrorCode::UnknownNode, "x").with_severity(ErrorSeverity::Warning);
        assert_eq!(error.severity, ErrorSeverity::Warning);
    }
}
