//! Structured error constructors for the workbench's SQLite store.

use pg_error::{AppError, ErrorCode};

pub(crate) fn sqlite(context: impl Into<String>, error: rusqlite::Error) -> AppError {
    let text = error.to_string();
    let corrupt = matches!(
        &error,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            )
    ) || text.contains("not a database")
        || text.contains("disk image is malformed");
    let code = if corrupt {
        ErrorCode::ProjectCorrupted
    } else {
        ErrorCode::StorageIoError
    };
    AppError::new(code, context).with_source(error)
}
