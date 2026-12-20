//! Structured error constructors for storage operations.
//!
//! Every public storage API returns `pg_error::AppResult`, keeping a stable
//! [`ErrorCode`] while preserving the original cause in the error chain.

use std::path::Path;

use pg_error::{AppError, ErrorCode};

pub(crate) fn io_at(
    path: &Path,
    source: impl std::error::Error + Send + Sync + 'static,
) -> AppError {
    let message = format!("storage I/O failed: {}", path.display());
    AppError::new(ErrorCode::StorageIoError, message)
        .with_source(source)
        .with_field("path", path.display().to_string())
}

pub(crate) fn corrupt(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::ProjectCorrupted, message)
}

pub(crate) fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

pub(crate) fn stale(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::StaleData, message)
}

pub(crate) fn not_found(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::ProjectNotFound, message)
}

pub(crate) fn sqlite(context: impl Into<String>, error: rusqlite::Error) -> AppError {
    let corrupt_db = matches!(
        &error,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            )
    ) || {
        let text = error.to_string();
        text.contains("not a database") || text.contains("disk image is malformed")
    };
    let code = if corrupt_db {
        ErrorCode::ProjectCorrupted
    } else {
        ErrorCode::StorageIoError
    };
    AppError::new(code, context).with_source(error)
}

pub(crate) fn json(context: impl Into<String>, error: serde_json::Error) -> AppError {
    AppError::new(ErrorCode::ProjectCorrupted, context).with_source(error)
}
