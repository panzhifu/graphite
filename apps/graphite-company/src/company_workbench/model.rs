//! Stable identifiers and plain data for the company task ledger.
//!
//! Employees and departments are stored only as stable IDs. Names, skills,
//! and reporting lines are read through the existing company/roster
//! interfaces by the host; this module never copies those tables.

use std::fmt;

pub use graphite_company_model::Priority;
use graphite_company_model::{CanvasRef, PinnedDocState};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::DocumentId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! define_string_id {
    ($name:ident, $label:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> AppResult<Self> {
                let value = value.into();
                let value = value.trim().to_owned();
                if value.is_empty() {
                    return Err(AppError::new(
                        ErrorCode::InvalidArgument,
                        concat!($label, " must not be empty"),
                    ));
                }
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

define_string_id!(EmployeeId, "employee id");
define_string_id!(DepartmentId, "department id");

impl EmployeeId {
    /// Stable identity of God, the only non-roster reviewer kind.
    pub fn god() -> Self {
        Self("God".to_owned())
    }

    pub fn is_god(&self) -> bool {
        self.0 == "God"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskId(Uuid);

impl TaskId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }

    pub fn parse(value: &str) -> Result<Self, uuid::Error> {
        Ok(Self(Uuid::parse_str(value)?))
    }

    pub const fn get(self) -> Uuid {
        self.0
    }
}

impl Default for TaskId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TaskStatus {
    Proposed,
    Ready,
    InProgress,
    AwaitingDocumentReview,
    Completed,
    Blocked,
    Cancelled,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Proposed => "Proposed",
            Self::Ready => "Ready",
            Self::InProgress => "InProgress",
            Self::AwaitingDocumentReview => "AwaitingDocumentReview",
            Self::Completed => "Completed",
            Self::Blocked => "Blocked",
            Self::Cancelled => "Cancelled",
        })
    }
}

/// One document whose visible content changed between baseline and candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDiff {
    pub reference: CanvasRef,
    pub before_version: u64,
    pub before_hash: String,
    pub after_version: u64,
    pub after_hash: String,
}

impl DocumentDiff {
    pub fn canvas_id(&self) -> DocumentId {
        self.reference.canvas_id
    }
}

/// Who may leave a human review decision. AI advisors are deliberately a
/// separate concept ([`AiSuggestion`]) and hold no value of this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewerKind {
    God,
    Boss,
    DepartmentSupervisor,
}

/// Verified reviewer identity minted by a trusted authority.
///
/// Fields are private and construction is crate-internal: callers cannot
/// self-attest a reviewer kind or department. The host mints these only
/// through a [`ReviewerAuthority`] backed by the company/roster lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewAuthorization {
    reviewer_id: EmployeeId,
    kind: ReviewerKind,
    department_id: Option<DepartmentId>,
}

impl ReviewAuthorization {
    pub(crate) fn mint(
        reviewer_id: EmployeeId,
        kind: ReviewerKind,
        department_id: Option<DepartmentId>,
    ) -> Self {
        Self {
            reviewer_id,
            kind,
            department_id,
        }
    }

    pub fn reviewer_id(&self) -> &EmployeeId {
        &self.reviewer_id
    }

    pub fn kind(&self) -> ReviewerKind {
        self.kind
    }

    pub fn department_id(&self) -> Option<&DepartmentId> {
        self.department_id.as_ref()
    }
}

/// Trust boundary for reviewer identity. Implementations must verify the
/// reviewer against the company/roster source of truth: God only for the
/// God identity, department supervisor only when the employee is that
/// department's supervisor. Self-declared ids or kinds are never trusted.
pub trait ReviewerAuthority {
    fn authorize(
        &self,
        reviewer_id: &EmployeeId,
        task_department: Option<&DepartmentId>,
    ) -> AppResult<ReviewAuthorization>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewOutcome {
    Accepted,
    Rejected,
    ChangesRequested,
}

/// A human review decision left as an auditable record.
///
/// `reviewed_hashes` pins what the reviewer actually saw: one content hash
/// per document reference. Acceptance revalidates these against the live
/// candidate, so content changed after review invalidates the decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDecision {
    reviewer_id: EmployeeId,
    reviewer_kind: ReviewerKind,
    /// Department the supervisor acts for; ignored for God.
    department_id: Option<DepartmentId>,
    outcome: ReviewOutcome,
    reviewed_hashes: Vec<ReviewedDocumentHash>,
    comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedDocumentHash {
    pub reference: CanvasRef,
    pub content_hash: String,
}

impl ReviewDecision {
    pub fn reviewed_hash_for(&self, reference: CanvasRef) -> Option<&str> {
        self.reviewed_hashes
            .iter()
            .find(|entry| entry.reference == reference)
            .map(|entry| entry.content_hash.as_str())
    }

    pub fn reviewer_id(&self) -> &EmployeeId {
        &self.reviewer_id
    }

    pub fn reviewer_kind(&self) -> ReviewerKind {
        self.reviewer_kind
    }

    pub fn department_id(&self) -> Option<&DepartmentId> {
        self.department_id.as_ref()
    }

    pub fn outcome(&self) -> ReviewOutcome {
        self.outcome
    }

    pub fn reviewed_hashes(&self) -> &[ReviewedDocumentHash] {
        &self.reviewed_hashes
    }

    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    pub fn reviewed_hashes_len(&self) -> usize {
        self.reviewed_hashes.len()
    }

    /// Builds a decision stamped from a verified authorization; reviewer
    /// identity fields cannot be supplied by the caller.
    pub fn from_candidate(
        authorization: &ReviewAuthorization,
        outcome: ReviewOutcome,
        candidate: &[PinnedDocState],
        comment: Option<String>,
    ) -> Self {
        Self {
            reviewer_id: authorization.reviewer_id.clone(),
            reviewer_kind: authorization.kind,
            department_id: authorization.department_id.clone(),
            outcome,
            reviewed_hashes: candidate
                .iter()
                .map(|pin| ReviewedDocumentHash {
                    reference: pin.reference,
                    content_hash: pin.content_hash.clone(),
                })
                .collect(),
            comment,
        }
    }
}

/// An AI suggestion. It is advisory only: it has no constructor path into
/// [`ReviewDecision`] and can never complete a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSuggestion {
    pub advisor_id: EmployeeId,
    pub rationale: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskPullRequestState {
    #[default]
    Open,
    Merged,
    Closed,
}

/// Pull request snapshot linked to a task. Stored inside the task JSON so
/// existing rows keep loading through `#[serde(default)]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPullRequest {
    pub repository: String,
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: TaskPullRequestState,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub head_ref: String,
    #[serde(default)]
    pub base_ref: String,
    #[serde(default)]
    pub head_sha: String,
    #[serde(default)]
    pub head_repository: Option<String>,
    #[serde(default)]
    pub merge_commit: Option<String>,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub mergeable: Option<String>,
    #[serde(default)]
    pub review_decision: Option<String>,
    #[serde(default)]
    pub checks_total: u32,
    #[serde(default)]
    pub checks_passing: u32,
    #[serde(default)]
    pub checks_failing: u32,
    #[serde(default)]
    pub checks_pending: u32,
    #[serde(default)]
    pub commit_count: u32,
    #[serde(default)]
    pub synced_at: i64,
}

impl TaskPullRequest {
    pub fn from_snapshot(snapshot: &pg_github::PullRequest, synced_at: i64) -> Self {
        Self {
            repository: snapshot.repository.full_name(),
            number: snapshot.number,
            url: snapshot.url.clone(),
            title: snapshot.title.clone(),
            state: match snapshot.state {
                pg_github::PullRequestState::Open => TaskPullRequestState::Open,
                pg_github::PullRequestState::Merged => TaskPullRequestState::Merged,
                pg_github::PullRequestState::Closed => TaskPullRequestState::Closed,
            },
            draft: snapshot.draft,
            head_ref: snapshot.head_ref.clone(),
            base_ref: snapshot.base_ref.clone(),
            head_sha: snapshot.head_sha.clone(),
            head_repository: snapshot
                .head_repository
                .as_ref()
                .map(pg_github::GitHubRepo::full_name),
            merge_commit: snapshot.merge_commit.clone(),
            merged_at: snapshot.merged_at.clone(),
            mergeable: snapshot.mergeable.clone(),
            review_decision: snapshot.review_decision.clone(),
            checks_total: snapshot.checks.total,
            checks_passing: snapshot.checks.passing,
            checks_failing: snapshot.checks.failing,
            checks_pending: snapshot.checks.pending,
            commit_count: snapshot.commit_count,
            synced_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEvent {
    pub sequence: u64,
    pub from: Option<TaskStatus>,
    pub to: TaskStatus,
    pub actor_id: Option<String>,
    pub note: Option<String>,
    /// Unix milliseconds when the transition was recorded (absent in legacy tasks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}
