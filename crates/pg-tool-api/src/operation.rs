use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Query,
    Reversible,
    Irreversible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMetadata {
    pub version: u32,
    pub kind: OperationKind,
}

/// The host supplies a stable, scoped target and the caller separately.
/// Reuse the same id only for retries of this exact request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OperationRequest<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub version: u32,
    pub target: &'a str,
    pub expected_version: Option<u64>,
    pub arguments: &'a Value,
    pub reversible_batch: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationPhase {
    Access,
    Confirm,
    Commit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Confirmed,
}

/// Opaque references only. The target keeps the result and inverse operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub version: u64,
    pub change_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationOutcome {
    Committed(Option<Receipt>),
    /// The host has verified that no change took effect.
    NotCommitted,
    /// A timeout or lost response is not proof that an operation failed.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationStatus {
    InProgress,
    Committed(Option<Receipt>),
    NotCommitted,
    Unknown { attempt: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationError {
    Denied,
    InvalidRequest,
    VersionConflict,
    IdConflict,
    ConfirmationRequired,
    IrreversibleBatch,
    Cancelled,
    Capacity,
    StaleResolution,
    Unavailable,
}

impl std::fmt::Display for OperationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "operation rejected ({self:?})")
    }
}
impl std::error::Error for OperationError {}
