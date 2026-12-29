use graphite_company_model::{CanvasRef, MemoryCanvasResolver};
use pg_error::ErrorCode;
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, Decision, Document, DocumentId, EventId,
    KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Revision, Transaction,
    TransactionId, Transform2D,
};

use super::ledger::{MemoryTaskRepository, TaskLedger, TaskRepository};
use super::model::TaskStatus;
use super::model::{
    AiSuggestion, DepartmentId, EmployeeId, Priority, ReviewAuthorization, ReviewOutcome,
    ReviewerAuthority, ReviewerKind, TaskPullRequest, TaskPullRequestState,
};
use super::task::Task;
use pg_error::{AppError, ErrorCode as DecisionCode};

/// Test-double authority: verifies identity against the in-test roster
/// mapping instead of trusting caller-supplied kind/department fields.
struct TestAuthority {
    supervisors: Vec<(EmployeeId, DepartmentId)>,
}

impl ReviewerAuthority for TestAuthority {
    fn authorize(
        &self,
        reviewer_id: &EmployeeId,
        task_department: Option<&DepartmentId>,
    ) -> pg_error::AppResult<ReviewAuthorization> {
        if reviewer_id.is_god() {
            return Ok(ReviewAuthorization::mint(
                reviewer_id.clone(),
                ReviewerKind::God,
                None,
            ));
        }
        let dept = task_department.ok_or_else(|| {
            AppError::new(DecisionCode::PermissionDenied, "task has no department")
        })?;
        let known = self
            .supervisors
            .iter()
            .any(|(id, d)| id == reviewer_id && d == dept);
        if known {
            Ok(ReviewAuthorization::mint(
                reviewer_id.clone(),
                ReviewerKind::DepartmentSupervisor,
                Some(dept.clone()),
            ))
        } else {
            Err(AppError::new(
                DecisionCode::PermissionDenied,
                "not a verified department supervisor",
            ))
        }
    }
}

fn authority() -> TestAuthority {
    TestAuthority {
        supervisors: vec![(
            EmployeeId::new("GH-0002").unwrap(),
            DepartmentId::new("engineering").unwrap(),
        )],
    }
}

fn god_auth() -> ReviewAuthorization {
    ReviewAuthorization::mint(EmployeeId::god(), ReviewerKind::God, None)
}

fn doc() -> (Document, ActorId, NodeId) {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "editors-write".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete, Action::Read],
    });
    let node = NodeId::from_u128(9);
    document
        .commit(Transaction::new(
            TransactionId::from_u128(100),
            actor,
            vec![Command::new(
                EventId::new(),
                TransactionId::from_u128(100),
                actor,
                Revision::new(1, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: node,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 100.0, 60.0),
                },
            )],
        ))
        .unwrap();
    (document, actor, node)
}

fn rename(document: &mut Document, actor: ActorId, tx: u128, revision: u64, name: &str) {
    document
        .commit(Transaction::new(
            TransactionId::from_u128(tx),
            actor,
            vec![Command::new(
                EventId::new(),
                TransactionId::from_u128(tx),
                actor,
                Revision::new(revision, actor),
                vec![],
                ResolvedCommand::RenameNode {
                    id: NodeId::from_u128(9),
                    name: name.into(),
                },
            )],
        ))
        .unwrap();
}

fn resolver<'a>(documents: &[&'a Document]) -> MemoryCanvasResolver<'a> {
    let mut resolver = MemoryCanvasResolver::new();
    for document in documents {
        resolver.insert(document);
    }
    resolver
}

fn reference(document: &Document, node: NodeId) -> CanvasRef {
    CanvasRef {
        canvas_id: document.id,
        node_id: node,
    }
}

fn department() -> DepartmentId {
    DepartmentId::new("engineering").unwrap()
}

fn make_task(refs: Vec<CanvasRef>) -> Task {
    Task::new(
        "write the doc",
        Some(department()),
        Some(EmployeeId::new("GH-0004").unwrap()),
        refs,
    )
    .unwrap()
}

fn god_acceptance() -> ReviewAuthorization {
    god_auth()
}

#[test]
fn same_node_id_in_different_canvases_is_not_confused() {
    let (mut first, actor, node) = doc();
    let (second, _, _) = doc();
    assert_ne!(first.id, second.id);
    let first_ref = reference(&first, node);
    let second_ref = reference(&second, node);
    let mut task = make_task(vec![first_ref, second_ref]);
    task.mark_ready().unwrap();
    task.start(&resolver(&[&first, &second])).unwrap();
    assert_ne!(
        task.baseline_pins()[0].content_hash,
        task.baseline_pins()[1].content_hash
    );
    rename(&mut first, actor, 101, 2, "changed");
    let resolver = resolver(&[&first, &second]);
    assert_eq!(
        task.recheck_document(&resolver, first_ref).unwrap(),
        graphite_company_model::PinStatus::Changed
    );
    assert_eq!(
        task.recheck_document(&resolver, second_ref).unwrap(),
        graphite_company_model::PinStatus::Unchanged
    );
    task.propose_completion(&resolver).unwrap();
    assert_eq!(task.diffs().len(), 1);
    assert_eq!(task.diffs()[0].reference, first_ref);
}

#[test]
fn unchanged_documents_cannot_complete() {
    let (document, _, node) = doc();
    let mut task = make_task(vec![reference(&document, node)]);
    task.mark_ready().unwrap();
    let resolver = resolver(&[&document]);
    task.start(&resolver).unwrap();
    let error = task.propose_completion(&resolver).unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleData);
    assert_eq!(task.status(), TaskStatus::InProgress);
    assert!(task.candidate_pins().is_empty());
}

#[test]
fn change_after_review_invalidates_the_review() {
    let (mut document, actor, node) = doc();
    let mut task = make_task(vec![reference(&document, node)]);
    task.mark_ready().unwrap();
    task.start(&resolver(&[&document])).unwrap();
    rename(&mut document, actor, 101, 2, "v2");
    task.propose_completion(&resolver(&[&document])).unwrap();
    let decision = god_acceptance();
    rename(&mut document, actor, 102, 3, "v3-after-review");
    let error = task
        .apply_review(
            &decision,
            ReviewOutcome::Accepted,
            Some("looks good".into()),
            &resolver(&[&document]),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleData);
    assert_eq!(task.status(), TaskStatus::InProgress);
    assert_eq!(task.review_history().len(), 1);
    assert!(task.candidate_pins().is_empty());
    task.propose_completion(&resolver(&[&document])).unwrap();
    let fresh = god_acceptance();
    task.apply_review(
        &fresh,
        ReviewOutcome::Accepted,
        Some("looks good".into()),
        &resolver(&[&document]),
    )
    .unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
}

#[test]
fn missing_node_fails_start_atomically() {
    let (document, _, node) = doc();
    let missing = CanvasRef {
        canvas_id: document.id,
        node_id: NodeId::from_u128(999),
    };
    let mut task = make_task(vec![reference(&document, node), missing]);
    task.mark_ready().unwrap();
    let error = task.start(&resolver(&[&document])).unwrap_err();
    assert_eq!(error.code, ErrorCode::UnknownNode);
    assert_eq!(task.status(), TaskStatus::Ready);
    assert!(task.baseline_pins().is_empty());
    let missing_canvas = CanvasRef {
        canvas_id: DocumentId::from_u128(123),
        node_id: node,
    };
    let mut task = make_task(vec![missing_canvas]);
    task.mark_ready().unwrap();
    let error = task.start(&resolver(&[&document])).unwrap_err();
    assert_eq!(error.code, ErrorCode::ProjectNotFound);
    assert_eq!(task.status(), TaskStatus::Ready);
}

#[test]
fn illegal_transitions_are_rejected() {
    let (document, _, node) = doc();
    let mut task = make_task(vec![reference(&document, node)]);
    let resolver = resolver(&[&document]);
    assert_eq!(
        task.start(&resolver).unwrap_err().code,
        ErrorCode::CommandRejected
    );
    task.mark_ready().unwrap();
    assert_eq!(
        task.propose_completion(&resolver).unwrap_err().code,
        ErrorCode::CommandRejected
    );
    task.start(&resolver).unwrap();
    assert_eq!(
        task.start(&resolver).unwrap_err().code,
        ErrorCode::CommandRejected
    );
    assert_eq!(
        task.apply_review(&god_acceptance(), ReviewOutcome::Accepted, None, &resolver)
            .unwrap_err()
            .code,
        ErrorCode::CommandRejected
    );
    let mut empty = make_task(vec![]);
    assert_eq!(
        empty.mark_ready().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
}

#[test]
fn ai_suggestion_is_advisory_and_human_identity_is_required() {
    let (mut document, actor, node) = doc();
    let mut task = make_task(vec![reference(&document, node)]);
    task.mark_ready().unwrap();
    task.start(&resolver(&[&document])).unwrap();
    rename(&mut document, actor, 101, 2, "v2");
    task.propose_completion(&resolver(&[&document])).unwrap();
    task.record_ai_suggestion(AiSuggestion {
        advisor_id: EmployeeId::new("GH-0004").unwrap(),
        rationale: "diff looks complete".into(),
    })
    .unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingDocumentReview);
    assert!(task.review_history().is_empty());
    let authority = authority();
    let impostor = EmployeeId::new("GH-0001").unwrap();
    assert_eq!(
        authority
            .authorize(&impostor, task.department_id())
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied,
        "unverified employee must not be minted as supervisor"
    );
    let supervisor = authority
        .authorize(&EmployeeId::new("GH-0002").unwrap(), task.department_id())
        .unwrap();
    task.apply_review(
        &supervisor,
        ReviewOutcome::Rejected,
        Some("needs more".into()),
        &resolver(&[&document]),
    )
    .unwrap();
    assert_eq!(task.status(), TaskStatus::InProgress);
    task.propose_completion(&resolver(&[&document])).unwrap();
    let supervisor = authority
        .authorize(&EmployeeId::new("GH-0002").unwrap(), task.department_id())
        .unwrap();
    task.apply_review(
        &supervisor,
        ReviewOutcome::Accepted,
        None,
        &resolver(&[&document]),
    )
    .unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
    assert_eq!(
        task.cancel("too late").unwrap_err().code,
        ErrorCode::CommandRejected
    );
}

#[test]
fn cross_canvas_submit_failure_blocks_with_partial_progress() {
    let (mut first, actor, node) = doc();
    let (second, _, _) = doc();
    let mut ledger = TaskLedger::new(MemoryTaskRepository::new());
    let task = make_task(vec![reference(&first, node), reference(&second, node)]);
    let id = task.id();
    ledger.create(task).unwrap();
    ledger.mark_ready(id).unwrap();
    ledger.start(id, &resolver(&[&first, &second])).unwrap();
    rename(&mut first, actor, 101, 2, "changed");
    let only_first = resolver(&[&first]);
    let error = ledger.propose_completion(id, &only_first).unwrap_err();
    assert_eq!(error.code, ErrorCode::ProjectNotFound);
    let blocked = ledger.get(id).unwrap();
    assert_eq!(blocked.status(), TaskStatus::Blocked);
    assert_eq!(blocked.partial_diffs().len(), 1);
    assert_eq!(blocked.partial_diffs()[0].reference.canvas_id, first.id);
    ledger.resume(id).unwrap();
    let resumed = ledger.get(id).unwrap();
    assert_eq!(resumed.status(), TaskStatus::InProgress);
    assert_eq!(resumed.baseline_pins().len(), 2);
    ledger
        .propose_completion(id, &resolver(&[&first, &second]))
        .unwrap();
    assert_eq!(
        ledger.get(id).unwrap().status(),
        TaskStatus::AwaitingDocumentReview
    );
}

struct FailingOnceRepo {
    inner: MemoryTaskRepository,
    fail_next_update: bool,
}

impl TaskRepository for FailingOnceRepo {
    fn insert(&mut self, task: Task) -> pg_error::AppResult<Task> {
        self.inner.insert(task)
    }
    fn get(&self, id: super::model::TaskId) -> pg_error::AppResult<Task> {
        self.inner.get(id)
    }
    fn update(&mut self, task: Task, expected_revision: u64) -> pg_error::AppResult<Task> {
        if self.fail_next_update {
            self.fail_next_update = false;
            return Err(pg_error::AppError::new(
                ErrorCode::Internal,
                "simulated storage failure",
            ));
        }
        self.inner.update(task, expected_revision)
    }
    fn list(&self) -> pg_error::AppResult<Vec<Task>> {
        self.inner.list()
    }
}

#[test]
fn cas_rejects_stale_revision_and_persist_preserves_business_error() {
    let (document, _, node) = doc();
    let mut repo = MemoryTaskRepository::new();
    let task = make_task(vec![reference(&document, node)]);
    let id = task.id();
    repo.insert(task).unwrap();
    let mut winner = repo.get(id).unwrap();
    let mut stale = repo.get(id).unwrap();
    winner.mark_ready().unwrap();
    repo.update(winner, stale.revision()).unwrap();
    stale.mark_ready().unwrap();
    let conflict = repo.update(stale, 0).unwrap_err();
    assert_eq!(conflict.code, ErrorCode::StaleData);
    assert_eq!(conflict.fields["expected_revision"], "0");
    assert_eq!(conflict.fields["actual_revision"], "1");

    let mut ledger = TaskLedger::new(FailingOnceRepo {
        inner: MemoryTaskRepository::new(),
        fail_next_update: false,
    });
    let task = make_task(vec![reference(&document, node)]);
    let id = task.id();
    ledger.create(task).unwrap();
    ledger.repository_mut().fail_next_update = true;
    let error = ledger.mark_ready(id).unwrap_err();
    assert_eq!(error.code, ErrorCode::Internal);
}

#[test]
fn invariants_not_bypassable_via_public_api() {
    let (document, _, node) = doc();
    let mut task = make_task(vec![reference(&document, node)]);
    let resolver = resolver(&[&document]);
    assert_eq!(
        task.start(&resolver).unwrap_err().code,
        ErrorCode::CommandRejected
    );
    assert_eq!(task.revision(), 0);
    assert!(task.baseline_pins().is_empty());
    assert!(task.candidate_pins().is_empty());
    assert_eq!(task.status(), TaskStatus::Proposed);
}

#[test]
fn task_serializes_through_json() {
    let (document, _, node) = doc();
    let mut task = make_task(vec![reference(&document, node)]);
    task.mark_ready().unwrap();
    let json = serde_json::to_string(&task).unwrap();
    assert!(!json.contains("\"priority\""));
    let restored: Task = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.priority(), Priority::Normal);
    assert_eq!(restored, task);

    let urgent = task.with_priority(Priority::Urgent);
    let json = serde_json::to_string(&urgent).unwrap();
    assert!(json.contains("\"priority\":\"urgent\""));
    let restored: Task = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.priority(), Priority::Urgent);
    assert_eq!(restored, urgent);
}

fn pull_request_link(number: u64, state: TaskPullRequestState) -> TaskPullRequest {
    TaskPullRequest {
        repository: "owner/project".into(),
        number,
        url: format!("https://github.com/owner/project/pull/{number}"),
        title: "PR".into(),
        state,
        draft: false,
        head_ref: "company/task-pr".into(),
        base_ref: "main".into(),
        head_sha: "abc123".into(),
        head_repository: Some("owner/project".into()),
        merge_commit: (state == TaskPullRequestState::Merged).then(|| "merge123".into()),
        merged_at: None,
        mergeable: Some("MERGEABLE".into()),
        review_decision: None,
        checks_total: 0,
        checks_passing: 0,
        checks_failing: 0,
        checks_pending: 0,
        commit_count: 1,
        synced_at: 10,
    }
}

#[test]
fn pull_request_link_serializes_and_merged_snapshot_completes_project_task() {
    let mut task = Task::new("project task", None, None, Vec::new())
        .unwrap()
        .with_project(Some("PRJ-0001".into()));
    let plain = serde_json::to_value(&task).unwrap();
    assert!(plain.get("pull_request").is_none());
    task.mark_ready().unwrap();
    let resolver = MemoryCanvasResolver::new();
    task.start(&resolver).unwrap();
    task.propose_completion(&resolver).unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingDocumentReview);
    let revision = task.revision();
    task.link_pull_request(pull_request_link(7, TaskPullRequestState::Open))
        .unwrap();
    assert_eq!(task.revision(), revision + 1);
    assert!(
        task.link_pull_request(pull_request_link(8, TaskPullRequestState::Open))
            .is_err()
    );
    let mut wrong = pull_request_link(7, TaskPullRequestState::Merged);
    wrong.repository = "owner/other".into();
    assert!(task.apply_pull_request_snapshot(wrong).is_err());
    task.apply_pull_request_snapshot(pull_request_link(7, TaskPullRequestState::Merged))
        .unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
    let last = task.events().last().unwrap();
    assert_eq!(last.actor_id.as_deref(), Some("github"));
    assert!(last.note.as_deref().unwrap().contains("PR #7"));
}

#[test]
fn project_only_task_review_does_not_require_document_hashes() {
    let mut task = Task::new("project only", None, None, Vec::new())
        .unwrap()
        .with_project(Some("PRJ-0001".into()));
    task.mark_ready().unwrap();
    let resolver = MemoryCanvasResolver::new();
    task.start(&resolver).unwrap();
    task.propose_completion(&resolver).unwrap();
    task.apply_review(
        &god_acceptance(),
        ReviewOutcome::Accepted,
        Some("done".into()),
        &resolver,
    )
    .unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
    assert_eq!(task.review_history().len(), 1);
}
