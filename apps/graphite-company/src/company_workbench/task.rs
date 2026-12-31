//! Task aggregate and its state machine.
//!
//! Content hashes are never computed here: every pin is produced (and
//! rechecked) by `graphite_company_model::DocumentPinService` through a host-supplied
//! [`CanvasResolver`]. This module owns only task status, baseline pins,
//! candidate pins, diffs, and review records, so the same transitions can
//! be tested against in-memory documents.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use graphite_company_model::{
    CanvasRef, CanvasResolver, DocumentPinService, PinStatus, PinnedDocState, Priority,
};
use pg_error::{AppError, AppResult, ErrorCode};
use serde::{Deserialize, Serialize};

use super::model::{
    AiSuggestion, DepartmentId, DocumentDiff, EmployeeId, ReviewAuthorization, ReviewDecision,
    ReviewOutcome, ReviewerKind, TaskEvent, TaskId, TaskPullRequest, TaskPullRequestState,
    TaskStatus,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMarkdown {
    pub reference: CanvasRef,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    id: TaskId,
    title: String,
    department_id: Option<DepartmentId>,
    assignee_id: Option<EmployeeId>,
    document_references: Vec<CanvasRef>,
    status: TaskStatus,
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    priority: Priority,
    baseline_pins: Vec<PinnedDocState>,
    candidate_pins: Vec<PinnedDocState>,
    #[serde(default)]
    baseline_markdown: Vec<TaskMarkdown>,
    #[serde(default)]
    candidate_markdown: Vec<TaskMarkdown>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pull_request: Option<TaskPullRequest>,
    diffs: Vec<DocumentDiff>,
    partial_diffs: Vec<DocumentDiff>,
    blocked_from: Option<TaskStatus>,
    blocked_reason: Option<String>,
    review_history: Vec<ReviewDecision>,
    ai_suggestions: Vec<AiSuggestion>,
    events: Vec<TaskEvent>,
    revision: u64,
    #[serde(default)]
    created_at: u64,
    #[serde(default)]
    updated_at: u64,
}

impl Task {
    pub fn new(
        title: impl Into<String>,
        department_id: Option<DepartmentId>,
        assignee_id: Option<EmployeeId>,
        document_references: Vec<CanvasRef>,
    ) -> AppResult<Self> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(invalid("task title must not be empty"));
        }
        let mut seen = BTreeSet::new();
        for reference in &document_references {
            let key = (reference.canvas_id, reference.node_id);
            if !seen.insert(key) {
                return Err(
                    invalid(format!("duplicate document reference {reference:?}"))
                        .with_field("canvas_id", reference.canvas_id.to_string())
                        .with_field("node_id", reference.node_id.to_string()),
                );
            }
        }
        let now = now_millis();
        Ok(Self {
            id: TaskId::new(),
            title,
            department_id,
            assignee_id,
            document_references,
            status: TaskStatus::Proposed,
            priority: Priority::Normal,
            baseline_pins: Vec::new(),
            candidate_pins: Vec::new(),
            baseline_markdown: Vec::new(),
            candidate_markdown: Vec::new(),
            project_id: None,
            pull_request: None,
            diffs: Vec::new(),
            partial_diffs: Vec::new(),
            blocked_from: None,
            blocked_reason: None,
            review_history: Vec::new(),
            ai_suggestions: Vec::new(),
            events: vec![TaskEvent {
                sequence: 0,
                from: None,
                to: TaskStatus::Proposed,
                actor_id: None,
                note: None,
                at: Some(now),
            }],
            revision: 0,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn id(&self) -> TaskId {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn department_id(&self) -> Option<&DepartmentId> {
        self.department_id.as_ref()
    }

    pub fn assignee_id(&self) -> Option<&EmployeeId> {
        self.assignee_id.as_ref()
    }

    pub fn document_references(&self) -> &[CanvasRef] {
        &self.document_references
    }

    pub fn status(&self) -> TaskStatus {
        self.status
    }

    pub fn priority(&self) -> Priority {
        self.priority
    }

    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    pub(super) fn set_priority(&mut self, next: Priority) -> AppResult<()> {
        if self.status.is_terminal() {
            return Err(self.illegal("set_priority"));
        }
        if self.priority == next {
            return Err(invalid("task priority is unchanged"));
        }
        self.bump_revision()?;
        self.priority = next;
        Ok(())
    }

    pub fn baseline_pins(&self) -> &[PinnedDocState] {
        &self.baseline_pins
    }

    pub fn candidate_pins(&self) -> &[PinnedDocState] {
        &self.candidate_pins
    }

    pub fn diffs(&self) -> &[DocumentDiff] {
        &self.diffs
    }

    pub fn baseline_markdown(&self) -> &[TaskMarkdown] {
        &self.baseline_markdown
    }

    pub fn candidate_markdown(&self) -> &[TaskMarkdown] {
        &self.candidate_markdown
    }

    pub fn project_id(&self) -> Option<&str> {
        self.project_id.as_deref()
    }

    pub fn with_project(mut self, project_id: Option<String>) -> Self {
        self.project_id = project_id;
        self
    }

    pub fn with_department(mut self, department_id: Option<DepartmentId>) -> Self {
        self.department_id = department_id;
        self
    }

    pub fn pull_request(&self) -> Option<&TaskPullRequest> {
        self.pull_request.as_ref()
    }

    pub fn link_pull_request(&mut self, pull_request: TaskPullRequest) -> AppResult<()> {
        if self.status.is_terminal() {
            return Err(self.illegal("link_pull_request"));
        }
        if let Some(existing) = &self.pull_request
            && (existing.repository != pull_request.repository
                || existing.number != pull_request.number)
        {
            return Err(invalid(
                "task is already linked to a different pull request",
            ));
        }
        if self.pull_request.as_ref() == Some(&pull_request) {
            return Ok(());
        }
        self.pull_request = Some(pull_request);
        self.bump_revision()
    }

    /// Refresh the linked pull request snapshot. A merged pull request completes
    /// an in-progress or awaiting-review task and records a GitHub event.
    pub fn apply_pull_request_snapshot(&mut self, pull_request: TaskPullRequest) -> AppResult<()> {
        let Some(existing) = &self.pull_request else {
            return Err(invalid("task has no linked pull request"));
        };
        if existing.repository != pull_request.repository || existing.number != pull_request.number
        {
            return Err(invalid(
                "pull request does not match the linked pull request",
            ));
        }
        let merged = pull_request.state == TaskPullRequestState::Merged;
        let number = pull_request.number;
        let changed = self.pull_request.as_ref() != Some(&pull_request);
        self.pull_request = Some(pull_request);
        let complete = merged
            && matches!(
                self.status,
                TaskStatus::InProgress | TaskStatus::AwaitingDocumentReview
            );
        if complete {
            self.transition(
                TaskStatus::Completed,
                Some("github".to_owned()),
                Some(format!("GitHub PR #{number} merged")),
            );
            Ok(())
        } else if changed {
            self.bump_revision()
        } else {
            Ok(())
        }
    }

    fn bump_revision(&mut self) -> AppResult<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("task revision exhausted"))?;
        self.updated_at = now_millis();
        Ok(())
    }

    pub fn partial_diffs(&self) -> &[DocumentDiff] {
        &self.partial_diffs
    }

    pub fn blocked_from(&self) -> Option<TaskStatus> {
        self.blocked_from
    }

    pub fn blocked_reason(&self) -> Option<&str> {
        self.blocked_reason.as_deref()
    }

    pub fn review_history(&self) -> &[ReviewDecision] {
        &self.review_history
    }

    pub fn ai_suggestions(&self) -> &[AiSuggestion] {
        &self.ai_suggestions
    }

    pub fn events(&self) -> &[TaskEvent] {
        &self.events
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn created_at(&self) -> u64 {
        self.created_at
    }

    pub fn updated_at(&self) -> u64 {
        self.updated_at
    }

    pub(super) fn reassign(&mut self, next: Option<EmployeeId>) -> AppResult<()> {
        if self.status.is_terminal() || self.assignee_id == next {
            return Err(self.illegal("reassign"));
        }
        self.bump_revision()?;
        self.assignee_id = next;
        Ok(())
    }

    pub(super) fn set_department(&mut self, next: Option<DepartmentId>) -> AppResult<()> {
        if !matches!(self.status, TaskStatus::Proposed | TaskStatus::Ready) {
            return Err(self.illegal("set_department"));
        }
        if self.department_id == next {
            return Err(invalid("task department is unchanged"));
        }
        self.bump_revision()?;
        self.department_id = next;
        Ok(())
    }

    pub(super) fn set_project(&mut self, next: Option<String>) -> AppResult<()> {
        if !matches!(self.status, TaskStatus::Proposed | TaskStatus::Ready) {
            return Err(self.illegal("set_project"));
        }
        if self.pull_request.is_some() {
            return Err(invalid(
                "cannot change project while a pull request is linked",
            ));
        }
        if next
            .as_deref()
            .is_some_and(|project_id| project_id.trim().is_empty())
        {
            return Err(invalid("project_id must not be empty"));
        }
        if self.project_id == next {
            return Err(invalid("task project is unchanged"));
        }
        self.bump_revision()?;
        self.project_id = next;
        Ok(())
    }

    pub fn mark_ready(&mut self) -> AppResult<()> {
        self.ensure_status(&[TaskStatus::Proposed], "mark_ready")?;
        if self.document_references.is_empty() && self.project_id.is_none() {
            return Err(invalid(
                "task needs at least one document reference or a project before Ready",
            ));
        }
        self.transition(TaskStatus::Ready, None, None);
        Ok(())
    }

    pub fn start<R: CanvasResolver>(&mut self, resolver: &R) -> AppResult<()> {
        self.ensure_status(&[TaskStatus::Ready], "start")?;
        let pins = self.pin_all(resolver)?;
        self.baseline_pins = pins;
        self.baseline_markdown = self.snapshot_markdown(resolver)?;
        self.candidate_markdown.clear();
        self.candidate_pins.clear();
        self.diffs.clear();
        self.partial_diffs.clear();
        let actor = self.assignee_id.as_ref().map(|id| id.to_string());
        self.transition(TaskStatus::InProgress, actor, None);
        Ok(())
    }

    pub fn propose_completion<R: CanvasResolver>(&mut self, resolver: &R) -> AppResult<()> {
        self.ensure_status(&[TaskStatus::InProgress], "propose_completion")?;
        let mut candidate = Vec::with_capacity(self.baseline_pins.len());
        let mut diffs = Vec::new();
        for baseline in &self.baseline_pins {
            match DocumentPinService::pin(resolver, baseline.reference) {
                Ok(current) => {
                    if current.content_hash != baseline.content_hash {
                        diffs.push(DocumentDiff {
                            reference: baseline.reference,
                            before_version: baseline.version,
                            before_hash: baseline.content_hash.clone(),
                            after_version: current.version,
                            after_hash: current.content_hash.clone(),
                        });
                    }
                    candidate.push(current);
                }
                Err(error) => {
                    self.partial_diffs = diffs;
                    let reason = error.to_string();
                    self.blocked_from = Some(TaskStatus::InProgress);
                    self.blocked_reason = Some(reason.clone());
                    self.transition(TaskStatus::Blocked, None, Some(reason));
                    return Err(error);
                }
            }
        }
        if diffs.is_empty() && !(self.project_id.is_some() && self.document_references.is_empty()) {
            return Err(AppError::new(
                ErrorCode::StaleData,
                "no associated document content changed since the baseline pin; completion cannot be claimed",
            )
            .with_field("task_id", self.id.to_string()));
        }
        self.candidate_pins = candidate;
        self.candidate_markdown = self.snapshot_markdown(resolver)?;
        self.diffs = diffs;
        self.partial_diffs.clear();
        self.transition(TaskStatus::AwaitingDocumentReview, None, None);
        Ok(())
    }

    fn snapshot_markdown<R: CanvasResolver>(&self, resolver: &R) -> AppResult<Vec<TaskMarkdown>> {
        let mut snapshot = Vec::with_capacity(self.document_references.len());
        for reference in &self.document_references {
            let document = resolver.resolve(reference.canvas_id)?;
            let markdown = super::document_adapter::export_document_markdown(document, *reference)
                .unwrap_or_default();
            snapshot.push(TaskMarkdown {
                reference: *reference,
                markdown,
            });
        }
        Ok(snapshot)
    }

    pub fn recheck_document<R: CanvasResolver>(
        &self,
        resolver: &R,
        reference: CanvasRef,
    ) -> AppResult<PinStatus> {
        let baseline = self
            .baseline_pins
            .iter()
            .find(|pin| pin.reference == reference)
            .ok_or_else(|| {
                invalid("document is not part of this task baseline")
                    .with_field("canvas_id", reference.canvas_id.to_string())
                    .with_field("node_id", reference.node_id.to_string())
            })?;
        DocumentPinService::recheck(resolver, baseline)
    }

    pub fn apply_review<R: CanvasResolver>(
        &mut self,
        authorization: &ReviewAuthorization,
        outcome: ReviewOutcome,
        comment: Option<String>,
        resolver: &R,
    ) -> AppResult<()> {
        self.ensure_status(&[TaskStatus::AwaitingDocumentReview], "apply_review")?;
        self.check_authorization(authorization)?;
        if self.candidate_pins.is_empty()
            && !(self.project_id.is_some() && self.document_references.is_empty())
        {
            return Err(invalid("review decision carries no reviewed hashes"));
        }
        let decision =
            ReviewDecision::from_candidate(authorization, outcome, &self.candidate_pins, comment);
        match decision.outcome() {
            ReviewOutcome::Accepted => self.accept(decision, resolver),
            ReviewOutcome::Rejected | ReviewOutcome::ChangesRequested => {
                let reviewer = decision.reviewer_id().to_string();
                self.review_history.push(decision);
                self.candidate_pins.clear();
                self.candidate_markdown.clear();
                self.diffs.clear();
                self.transition(
                    TaskStatus::InProgress,
                    Some(reviewer),
                    Some("review requested changes; re-proposal required".to_owned()),
                );
                Ok(())
            }
        }
    }

    fn accept<R: CanvasResolver>(
        &mut self,
        decision: ReviewDecision,
        resolver: &R,
    ) -> AppResult<()> {
        for candidate in &self.candidate_pins {
            let reviewed = decision
                .reviewed_hash_for(candidate.reference)
                .ok_or_else(|| {
                    invalid("review decision does not cover a candidate document")
                        .with_field("canvas_id", candidate.reference.canvas_id.to_string())
                        .with_field("node_id", candidate.reference.node_id.to_string())
                })?;
            if reviewed != candidate.content_hash {
                return Err(invalid("reviewed hash does not match the candidate hash")
                    .with_field("canvas_id", candidate.reference.canvas_id.to_string())
                    .with_field("node_id", candidate.reference.node_id.to_string()));
            }
        }
        if decision.reviewed_hashes_len() != self.candidate_pins.len() {
            return Err(invalid(
                "review decision covers a different document set than the candidate",
            ));
        }
        let mut stale: Option<CanvasRef> = None;
        for candidate in &self.candidate_pins {
            let current = DocumentPinService::pin(resolver, candidate.reference)?;
            if current.content_hash != candidate.content_hash {
                stale = Some(candidate.reference);
                break;
            }
        }
        if let Some(reference) = stale {
            let reviewer = decision.reviewer_id().to_string();
            self.review_history.push(decision);
            self.candidate_pins.clear();
            self.candidate_markdown.clear();
            self.diffs.clear();
            self.transition(
                TaskStatus::InProgress,
                Some(reviewer),
                Some("review invalidated: document changed after review".to_owned()),
            );
            return Err(AppError::new(
                ErrorCode::StaleData,
                "document changed after review; the review no longer applies",
            )
            .with_field("canvas_id", reference.canvas_id.to_string())
            .with_field("node_id", reference.node_id.to_string()));
        }
        if self.diffs.is_empty()
            && !(self.project_id.is_some() && self.document_references.is_empty())
        {
            return Err(invalid("cannot accept a completion with no document diffs"));
        }
        let reviewer = decision.reviewer_id().to_string();
        self.review_history.push(decision);
        self.candidate_markdown.clear();
        self.transition(TaskStatus::Completed, Some(reviewer), None);
        Ok(())
    }

    fn check_authorization(&self, authorization: &ReviewAuthorization) -> AppResult<()> {
        match authorization.kind() {
            ReviewerKind::God => {
                if !authorization.reviewer_id().is_god() {
                    return Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "God review must come from God",
                    )
                    .with_field("reviewer_id", authorization.reviewer_id().to_string()));
                }
                Ok(())
            }
            ReviewerKind::Boss => Ok(()),
            ReviewerKind::DepartmentSupervisor => {
                match (authorization.department_id(), self.department_id.as_ref()) {
                    (Some(given), Some(expected)) if given == expected => Ok(()),
                    _ => Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "only the owning department's supervisor may review this task",
                    )
                    .with_field("reviewer_id", authorization.reviewer_id().to_string())),
                }
            }
        }
    }

    pub fn record_ai_suggestion(&mut self, suggestion: AiSuggestion) -> AppResult<()> {
        self.ensure_status(
            &[
                TaskStatus::Proposed,
                TaskStatus::Ready,
                TaskStatus::InProgress,
                TaskStatus::AwaitingDocumentReview,
                TaskStatus::Blocked,
            ],
            "record_ai_suggestion",
        )?;
        self.ai_suggestions.push(suggestion);
        self.bump_revision()?;
        Ok(())
    }

    pub fn block(&mut self, reason: impl Into<String>) -> AppResult<()> {
        self.ensure_status(
            &[
                TaskStatus::Proposed,
                TaskStatus::Ready,
                TaskStatus::InProgress,
                TaskStatus::AwaitingDocumentReview,
            ],
            "block",
        )?;
        self.blocked_from = Some(self.status);
        self.blocked_reason = Some(reason.into());
        let reason = self.blocked_reason.clone();
        self.transition(TaskStatus::Blocked, None, reason);
        Ok(())
    }

    pub fn resume(&mut self) -> AppResult<()> {
        self.ensure_status(&[TaskStatus::Blocked], "resume")?;
        let target = self.blocked_from.unwrap_or(TaskStatus::Ready);
        self.blocked_from = None;
        self.blocked_reason = None;
        self.partial_diffs.clear();
        self.transition(target, None, None);
        Ok(())
    }

    pub fn cancel(&mut self, reason: impl Into<String>) -> AppResult<()> {
        if self.status.is_terminal() {
            return Err(self.illegal("cancel"));
        }
        self.transition(TaskStatus::Cancelled, None, Some(reason.into()));
        Ok(())
    }

    fn pin_all<R: CanvasResolver>(&self, resolver: &R) -> AppResult<Vec<PinnedDocState>> {
        let mut pins = Vec::with_capacity(self.document_references.len());
        for reference in &self.document_references {
            pins.push(DocumentPinService::pin(resolver, *reference)?);
        }
        Ok(pins)
    }

    fn ensure_status(&self, allowed: &[TaskStatus], action: &str) -> AppResult<()> {
        if allowed.contains(&self.status) {
            Ok(())
        } else {
            Err(self.illegal(action))
        }
    }

    fn illegal(&self, action: &str) -> AppError {
        AppError::new(
            ErrorCode::CommandRejected,
            format!("cannot {action} a task in status {}", self.status),
        )
        .with_field("task_id", self.id.to_string())
        .with_field("status", self.status.to_string())
    }

    fn transition(&mut self, to: TaskStatus, actor_id: Option<String>, note: Option<String>) {
        let from = self.status;
        self.status = to;
        self.revision += 1;
        let now = now_millis();
        self.updated_at = now;
        self.events.push(TaskEvent {
            sequence: self.events.len() as u64,
            from: Some(from),
            to,
            actor_id,
            note,
            at: Some(now),
        });
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_json_without_timestamps_decodes_and_transitions_refresh_updated_at() {
        let mut task = Task::new("timestamp task", None, None, Vec::new())
            .unwrap()
            .with_project(Some("PRJ-0001".into()));
        assert!(task.created_at() > 0);
        assert!(task.updated_at() >= task.created_at());
        let mut value = serde_json::to_value(&task).unwrap();
        value.as_object_mut().unwrap().remove("created_at");
        value.as_object_mut().unwrap().remove("updated_at");
        let legacy: Task = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.created_at(), 0);
        assert_eq!(legacy.updated_at(), 0);
        task.mark_ready().unwrap();
        assert!(task.events().last().unwrap().at.is_some());
        assert!(task.updated_at() >= task.created_at());
    }
}
