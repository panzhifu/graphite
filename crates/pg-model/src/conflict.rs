use serde::{Deserialize, Serialize};

use crate::{NodeId, TransactionId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Conflict {
    VersionMismatch {
        id: NodeId,
        expected: u64,
        actual: u64,
    },
    MissingDependency {
        transaction: TransactionId,
    },
    Invalid {
        reason: String,
    },
}

pub type CommitResult<T> = Result<T, Conflict>;
