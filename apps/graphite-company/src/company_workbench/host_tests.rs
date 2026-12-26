use super::super::ledger::{MemoryTaskRepository, TaskLedger};
use super::super::model::TaskStatus;
use super::super::task::Task;
use super::*;
use pg_error::ErrorCode;
use pg_model::{
    Action, ActorId, AttrValue, Attributes, CommandEngine, Decision, Document, DocumentId, EventId,
    NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Transaction, TransactionId,
    Transform2D,
};

fn engine(canvas: u128) -> (CommandEngine, ActorId) {
    let mut document = Document::new(DocumentId::from_u128(canvas));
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
    (CommandEngine::new(document), actor)
}

fn reference(canvas: u128, node: u128) -> CanvasRef {
    CanvasRef {
        canvas_id: DocumentId::from_u128(canvas),
        node_id: NodeId::from_u128(node),
    }
}

fn add_node(engine: &mut CommandEngine, actor: ActorId, node: u128) {
    let tx = TransactionId::new();
    let revision = engine.revision_for(actor);
    let content_revision = engine.revision_for(actor);
    let id = NodeId::from_u128(node);
    engine
        .submit(Transaction::new(
            tx,
            actor,
            vec![
                pg_model::Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    revision,
                    vec![],
                    ResolvedCommand::AddNode {
                        id,
                        kind: graphite_notes::COMPOSITE_KIND,
                        parent: None,
                        position: 0,
                        transform: Transform2D::at(0.0, 0.0, 100.0, 60.0),
                    },
                ),
                // A document node carries its block list; seed an empty one so
                // the node is recognised as composite from birth.
                pg_model::Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    content_revision,
                    vec![],
                    graphite_notes::initial_command(id, graphite_notes::COMPOSITE_KIND, "")
                        .unwrap(),
                ),
            ],
        ))
        .unwrap();
}

struct TestRoster;

impl RosterLookup for TestRoster {
    fn is_department_supervisor(
        &self,
        employee_id: &EmployeeId,
        department_id: &DepartmentId,
    ) -> bool {
        employee_id.as_str() == "GH-0002" && department_id.as_str() == "engineering"
    }

    fn is_god(&self, employee_id: &EmployeeId) -> bool {
        employee_id.is_god()
    }
}

fn dept() -> DepartmentId {
    DepartmentId::new("engineering").unwrap()
}

type Host =
    CompanyWorkbenchHost<MemoryTaskRepository, EngineMap, RosterReviewerAuthority<TestRoster>>;

fn host_with_two_canvases() -> (Host, ActorId, CanvasRef, CanvasRef) {
    let (mut first, actor) = engine(7001);
    let (mut second, _) = engine(7002);
    add_node(&mut first, actor, 9);
    add_node(&mut second, actor, 9);
    let mut engines = EngineMap::new();
    engines.insert(first);
    engines.insert(second);
    let host = CompanyWorkbenchHost::new(
        TaskLedger::new(MemoryTaskRepository::new()),
        engines,
        RosterReviewerAuthority::new(TestRoster),
    );
    (host, actor, reference(7001, 9), reference(7002, 9))
}

fn task_for(refs: Vec<CanvasRef>) -> Task {
    Task::new(
        "host wiring",
        Some(dept()),
        Some(EmployeeId::new("GH-0004").unwrap()),
        refs,
    )
    .unwrap()
}

#[test]
fn multi_canvas_same_node_id_isolation_and_wrong_canvas_rejected() {
    let (mut host, actor, first_ref, second_ref) = host_with_two_canvases();
    let task = task_for(vec![first_ref, second_ref]);
    let id = task.id();
    host.create_task(task).unwrap();
    host.mark_ready(id).unwrap();
    host.start_task(id).unwrap();
    let started = host.get_task(id).unwrap();
    assert_ne!(
        started.baseline_pins()[0].content_hash,
        started.baseline_pins()[1].content_hash
    );
    host.edit_document_markdown(first_ref, "# 标题\n\n改动正文。\n", actor, None)
        .unwrap();
    assert_eq!(
        host.recheck_document(id, first_ref).unwrap(),
        PinStatus::Changed
    );
    assert_eq!(
        host.recheck_document(id, second_ref).unwrap(),
        PinStatus::Unchanged
    );
    let wrong = reference(7999, 9);
    assert_eq!(
        host.pin_document(wrong).unwrap_err().code,
        ErrorCode::ProjectNotFound
    );
    host.propose_completion(id).unwrap();
    let proposed = host.get_task(id).unwrap();
    assert_eq!(proposed.diffs().len(), 1);
    assert_eq!(proposed.diffs()[0].reference, first_ref);
}

#[test]
fn edit_then_propose_succeeds_and_unedited_is_rejected() {
    let (mut host, actor, first_ref, _) = host_with_two_canvases();
    let task = task_for(vec![first_ref]);
    let id = task.id();
    host.create_task(task).unwrap();
    host.mark_ready(id).unwrap();
    host.start_task(id).unwrap();
    assert_eq!(
        host.propose_completion(id).unwrap_err().code,
        ErrorCode::StaleData,
        "no document change must not complete"
    );
    assert_eq!(host.get_task(id).unwrap().status(), TaskStatus::InProgress);
    host.edit_document_markdown(first_ref, "# 标题\n\n已编辑。\n", actor, None)
        .unwrap();
    host.propose_completion(id).unwrap();
    assert_eq!(
        host.get_task(id).unwrap().status(),
        TaskStatus::AwaitingDocumentReview
    );
}

#[test]
fn review_after_edit_is_invalidated_and_authorization_failures_do_not_mutate() {
    let (mut host, actor, first_ref, _) = host_with_two_canvases();
    let task = task_for(vec![first_ref]);
    let id = task.id();
    host.create_task(task).unwrap();
    host.mark_ready(id).unwrap();
    host.start_task(id).unwrap();
    host.edit_document_markdown(first_ref, "# 标题\n\nv2。\n", actor, None)
        .unwrap();
    host.propose_completion(id).unwrap();

    let impostor = EmployeeId::new("GH-0001").unwrap();
    assert_eq!(
        host.apply_review(id, &impostor, ReviewOutcome::Accepted, None)
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        host.get_task(id).unwrap().status(),
        TaskStatus::AwaitingDocumentReview,
        "failed authorization must not change task state"
    );

    let supervisor = EmployeeId::new("GH-0002").unwrap();
    host.edit_document_markdown(first_ref, "# 标题\n\nv3 改动。\n", actor, None)
        .unwrap();
    let error = host
        .apply_review(id, &supervisor, ReviewOutcome::Accepted, None)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleData);
    assert_eq!(host.get_task(id).unwrap().status(), TaskStatus::InProgress);
}

#[test]
fn supervisor_acceptance_completes_and_cas_conflict_is_visible() {
    let (mut host, actor, first_ref, _) = host_with_two_canvases();
    let task = task_for(vec![first_ref]);
    let id = task.id();
    host.create_task(task).unwrap();
    host.mark_ready(id).unwrap();
    host.start_task(id).unwrap();
    host.edit_document_markdown(first_ref, "# 标题\n\n完成正文。\n", actor, None)
        .unwrap();
    host.propose_completion(id).unwrap();
    let supervisor = EmployeeId::new("GH-0002").unwrap();
    host.apply_review(id, &supervisor, ReviewOutcome::Accepted, None)
        .unwrap();
    assert_eq!(host.get_task(id).unwrap().status(), TaskStatus::Completed);
    assert_eq!(
        host.cancel_task(id, "late").unwrap_err().code,
        ErrorCode::CommandRejected
    );
}
