//! UI projection of application errors.
//!
//! The application layer keeps `pg_error::AppError` with stable codes, fields
//! and a source chain. The UI stores only this small, cloneable projection:
//! the code and severity for localization plus an optional safe subject (a
//! file, canvas, project or plugin name). The technical message and chain are
//! logged once when the error crosses into the UI.

use pg_error::{AppError, ErrorCode, ErrorSeverity};
use std::fmt;

/// Safe subject fields copied from an `AppError` for display after the
/// localized base message.
const SUBJECT_FIELDS: [&str; 5] = ["file_name", "canvas_name", "project_name", "plugin", "path"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UiError {
    pub(crate) code: ErrorCode,
    pub(crate) severity: ErrorSeverity,
    pub(crate) subject: Option<String>,
}

impl UiError {
    /// Convert an application error, logging its structured detail once.
    pub(crate) fn from_app(error: &AppError) -> Self {
        pg_log::log_error(error);
        let subject = SUBJECT_FIELDS
            .iter()
            .find_map(|key| error.fields.get(*key).map(|value| safe_subject(key, value)))
            .filter(|value| !value.is_empty());
        Self {
            code: error.code,
            severity: error.severity,
            subject,
        }
    }

    /// A validation or UI-originated error not produced by a lower layer.
    pub(crate) fn local(code: ErrorCode) -> Self {
        Self {
            code,
            severity: code.default_severity(),
            subject: None,
        }
    }

    pub(crate) fn with_subject(mut self, subject: impl Into<String>) -> Self {
        let subject = subject.into();
        self.subject = (!subject.is_empty()).then_some(subject);
        self
    }

    /// Convert a local UI validation error into an application error so it
    /// can flow through `AppResult`-returning helpers.
    pub(crate) fn into_app_error(self) -> AppError {
        let mut error = AppError::new(self.code, "ui validation failed");
        if let Some(subject) = self.subject {
            error = error.with_field("file_name", subject);
        }
        error
    }

    /// Localized user-facing message derived only from the code.
    pub(crate) fn message(&self) -> String {
        let base = crate::i18n::error_message(self.code);
        match &self.subject {
            Some(subject) => format!("{base}: {subject}"),
            None => base,
        }
    }
}

/// Keep only the final component of path fields so a full home directory is
/// never shown in the UI.
fn safe_subject(key: &str, value: &str) -> String {
    if key == "path" {
        std::path::Path::new(value)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        value.to_owned()
    }
}

impl From<AppError> for UiError {
    fn from(error: AppError) -> Self {
        Self::from_app(&error)
    }
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

/// Local failure when no canvas/project is open.
pub(crate) fn no_open_canvas() -> UiError {
    UiError::local(ErrorCode::NoOpenCanvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_subject_is_reduced_to_file_name() {
        let error = AppError::new(ErrorCode::StorageIoError, "storage I/O failed")
            .with_field("path", "/home/alice/projects/demo.graphite");
        let ui = UiError::from(error);
        assert_eq!(ui.code, ErrorCode::StorageIoError);
        assert_eq!(ui.subject.as_deref(), Some("demo.graphite"));
    }

    #[test]
    fn explicit_name_field_wins_over_path() {
        let error = AppError::new(ErrorCode::ProjectNotFound, "missing")
            .with_field("file_name", "notes.graphite")
            .with_field("path", "/home/alice/projects/other.graphite");
        let ui = UiError::from(error);
        assert_eq!(ui.subject.as_deref(), Some("notes.graphite"));
    }
}
