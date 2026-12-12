//! Structured error implementations for pg-model errors.
//!
//! Each `fields()` uses an exhaustive match with no wildcard arm: adding a new
//! error variant makes this file fail to compile until its fields are handled.

use std::{collections::BTreeMap, fmt};

use pg_error::{AppError, ErrorCode, StructuredError};

use crate::{Conflict, EngineError, ValidationError};

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VersionMismatch {
                id,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "node {id} version mismatch: expected {expected}, got {actual}"
                )
            }
            Self::MissingDependency { transaction } => {
                write!(f, "missing transaction dependency {transaction}")
            }
            Self::Invalid { reason } => write!(f, "invalid operation: {reason}"),
        }
    }
}

impl std::error::Error for Conflict {}

impl StructuredError for Conflict {
    fn code(&self) -> ErrorCode {
        match self {
            Self::VersionMismatch { .. } => ErrorCode::CommandRejected,
            Self::MissingDependency { .. } => ErrorCode::ProjectCorrupted,
            Self::Invalid { reason } if reason == "permission denied" => {
                ErrorCode::PermissionDenied
            }
            Self::Invalid { .. } => ErrorCode::InvalidArgument,
        }
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::VersionMismatch {
                id,
                expected,
                actual,
            } => {
                fields.insert("node_id".into(), id.to_string());
                fields.insert("expected_version".into(), expected.to_string());
                fields.insert("actual_version".into(), actual.to_string());
            }
            Self::MissingDependency { transaction } => {
                fields.insert("transaction_id".into(), transaction.to_string());
            }
            Self::Invalid { reason } => {
                fields.insert("reason".into(), reason.clone());
            }
        }
        fields
    }
}

impl From<Conflict> for AppError {
    fn from(error: Conflict) -> Self {
        AppError::from_structured(error)
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "plugin validation failed: {}", self.reason)
    }
}

impl std::error::Error for ValidationError {}

impl StructuredError for ValidationError {
    fn code(&self) -> ErrorCode {
        ErrorCode::CommandRejected
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        fields.insert("reason".into(), self.reason.clone());
        fields
    }
}

impl From<ValidationError> for AppError {
    fn from(error: ValidationError) -> Self {
        AppError::from_structured(error)
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugin(_) => write!(f, "command rejected by plugin validation"),
            Self::Document(_) => write!(f, "document rejected the command"),
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Plugin(error) => Some(error),
            Self::Document(error) => Some(error),
        }
    }
}

impl StructuredError for EngineError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Plugin(_) => ErrorCode::CommandRejected,
            Self::Document(error) => error.code(),
        }
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::Plugin(error) => {
                fields.insert("origin".into(), "plugin".into());
                fields.extend(error.fields());
            }
            Self::Document(error) => {
                fields.insert("origin".into(), "document".into());
                fields.extend(error.fields());
            }
        }
        fields
    }
}

impl From<EngineError> for AppError {
    fn from(error: EngineError) -> Self {
        AppError::from_structured(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeId, TransactionId};

    #[test]
    fn conflict_fields_and_code() {
        let error = Conflict::VersionMismatch {
            id: NodeId::from_u128(7),
            expected: 1,
            actual: 2,
        };
        let fields = error.fields();
        assert_eq!(
            fields.get("expected_version").map(String::as_str),
            Some("1")
        );
        assert_eq!(fields.get("actual_version").map(String::as_str), Some("2"));
        let app = AppError::from(error);
        assert_eq!(app.code, ErrorCode::CommandRejected);
        assert!(app.downcast_source::<Conflict>().is_some());
    }

    #[test]
    fn missing_dependency_fields() {
        let error = Conflict::MissingDependency {
            transaction: TransactionId::from_u128(42),
        };
        let app = AppError::from(error);
        assert_eq!(app.code, ErrorCode::ProjectCorrupted);
        assert!(app.fields.contains_key("transaction_id"));
    }

    #[test]
    fn engine_error_sources_are_chained() {
        let error = EngineError::Document(Conflict::Invalid {
            reason: "bad".into(),
        });
        let app = AppError::from(error);
        assert_eq!(app.chain().len(), 2);
        assert!(app.fields.contains_key("origin"));
    }
}
