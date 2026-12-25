use std::cell::{Cell, RefCell};

use pg_error::ErrorCode;
use pg_history::{
    BusinessChange, BusinessHandler, BusinessRejection as Denied, DocumentHistory,
    HistoryDirection as Direction, HistoryError,
};
use pg_model::{
    Action, ActorId, Attributes, Command, CommandEngine, Decision, Document, DocumentSnapshot,
    EventId, KindId, NodeContent, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand,
    Revision, Transaction, TransactionId, Transform2D,
};

use super::assignment_change;
use crate::company_workbench::{
    ledger::{TaskLedger, TaskRepository},
    model::{EmployeeId, TaskId, TaskStatus},
    sqlite_task_repository::SqliteTaskRepository,
    task::Task,
};

type Ledger = TaskLedger<SqliteTaskRepository>;
const ACTOR: ActorId = ActorId::from_u128(1);
const NODE: NodeId = NodeId::from_u128(2);
const A: &str = "private-first";
const B: &str = "private-second";

fn employee(id: &str) -> EmployeeId {
    EmployeeId::new(id).unwrap()
}

fn change(id: TaskId, revision: u64, assignee: &str) -> BusinessChange {
    assignment_change(id, revision, Some(&employee(assignee))).unwrap()
}

fn allow(_: Direction, _: &Task, _: Option<&EmployeeId>) -> bool {
    true
}

fn rejected(reason: Denied) -> HistoryError {
    HistoryError::Business { index: 0, reason }
}

fn shared() -> (tempfile::TempDir, Ledger, Ledger, TaskId) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.sqlite");
    let mut first = TaskLedger::new(SqliteTaskRepository::open(&path).unwrap());
    let second = TaskLedger::new(SqliteTaskRepository::open(&path).unwrap());
    let task = Task::new("private-title", None, Some(employee(A)), vec![]).unwrap();
    let id = first.create(task).unwrap().id();
    for _ in 0..2 {
        first.block(id, "fixture").unwrap();
        first.resume(id).unwrap();
    }
    assert_eq!(second.get(id).unwrap().revision(), 4);
    (dir, first, second, id)
}

fn state(ledger: &Ledger, id: TaskId, revision: u64, name: &str, status: TaskStatus) {
    let task = ledger.get(id).unwrap();
    assert_eq!(task.revision(), revision);
    assert_eq!(task.assignee_id(), Some(&employee(name)));
    assert_eq!(task.status(), status);
}

fn transaction(engine: &CommandEngine, commands: Vec<ResolvedCommand>) -> Transaction {
    let tx = TransactionId::new();
    Transaction::new(
        tx,
        ACTOR,
        commands
            .into_iter()
            .enumerate()
            .map(|(i, cmd)| {
                Command::new(
                    EventId::new(),
                    tx,
                    ACTOR,
                    Revision::new(engine.lamport() + 1 + i as u64, ACTOR),
                    vec![],
                    cmd,
                )
            })
            .collect(),
    )
}

fn add() -> ResolvedCommand {
    ResolvedCommand::AddNode {
        id: NODE,
        kind: KindId::from_u128(84),
        parent: None,
        position: 0,
        transform: Transform2D::identity(),
    }
}

fn layout(engine: &CommandEngine, fail: bool) -> Transaction {
    let mut commands = vec![ResolvedCommand::SetTransform {
        id: NODE,
        transform: Transform2D::at(32., 12., 120., 80.),
    }];
    if fail {
        commands.push(add());
    }
    transaction(engine, commands)
}

fn canvas(id: TaskId) -> CommandEngine {
    let mut doc = Document::default();
    doc.set_local_actor(ACTOR);
    doc.register_principal(Principal::new(ACTOR, PrincipalKind::User));
    doc.policies_mut().add(Policy {
        id: "edit".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete],
    });
    let mut engine = CommandEngine::new(doc);
    engine.submit(transaction(&engine, vec![add()])).unwrap();
    let reference = ResolvedCommand::SetNodeContent {
        id: NODE,
        expected_version: engine.version_of(NODE),
        content: NodeContent::new(1, id.to_string().into_bytes()),
    };
    engine
        .submit(transaction(&engine, vec![reference]))
        .unwrap();
    assert_eq!(engine.drain_pending_edits().len(), 2);
    let mut restored = engine.document().clone();
    restored.clear_history();
    CommandEngine::new(restored)
}

#[test]
fn two_canvases_share_one_row_only_the_initiator_records_history() {
    let (_dir, mut first, second, id) = shared();
    let (mut a, b) = (canvas(id), canvas(id));
    assert_ne!(a.id, b.id);
    assert_eq!(
        a.nodes().get(NODE).unwrap().content,
        b.nodes().get(NODE).unwrap().content
    );
    let snapshot = DocumentSnapshot::from_document(&a);
    let conn = first.repository().connection();
    let writes = conn.total_changes();
    let mut handler = first.assignment_history(allow);
    let unit = DocumentHistory::new()
        .execute_business(&mut a, ACTOR, None, vec![change(id, 4, B)], &mut handler)
        .unwrap();
    state(&second, id, 5, B, TaskStatus::Proposed);
    assert_eq!((a.undo_manager().len(), b.undo_manager().len()), (1, 0));
    assert!(a.undo().is_err());
    assert_eq!(a.undo_with(&mut handler), Ok(Some(unit)));
    state(&second, id, 6, A, TaskStatus::Proposed);
    assert_eq!(a.redo_with(&mut handler), Ok(Some(unit)));
    state(&second, id, 7, B, TaskStatus::Proposed);
    drop(handler);
    assert_eq!(first.repository().connection().total_changes() - writes, 3);
    assert_eq!(second.list().unwrap().len(), 1);
    assert_eq!(DocumentSnapshot::from_document(&a), snapshot);
    assert!(a.drain_pending_edits().is_empty());
}

#[test]
fn close_on_b_preserves_both_cursors_and_winner_on_undo_and_redo() {
    for redo in [false, true] {
        let (_dir, mut first, mut second, id) = shared();
        let (mut a, b) = (canvas(id), canvas(id));
        let mut handler = first.assignment_history(allow);
        a.execute_business(ACTOR, None, vec![change(id, 4, B)], &mut handler)
            .unwrap();
        if redo {
            a.undo_with(&mut handler).unwrap();
        }
        let prior = (a.undo_manager().clone(), b.undo_manager().clone());
        second.cancel(id, "closed").unwrap();
        let result = if redo {
            a.redo_with(&mut handler)
        } else {
            a.undo_with(&mut handler)
        };
        assert_eq!(result, Err(rejected(Denied::VersionConflict)));
        let (version, owner) = if redo { (7, A) } else { (6, B) };
        state(&second, id, version, owner, TaskStatus::Cancelled);
        assert_eq!(
            a.execute_business(
                ACTOR,
                None,
                vec![change(id, version, "other")],
                &mut handler
            ),
            Err(rejected(Denied::Rejected))
        );
        assert_eq!(a.undo_manager(), &prior.0);
        assert_eq!(b.undo_manager(), &prior.1);
    }
}

#[test]
fn rechecks_current_permission_before_writing_and_on_replay() {
    let (_dir, mut first, second, id) = shared();
    let mut a = canvas(id);
    let allowed = Cell::new(false);
    let mut handler = first.assignment_history(|_, task, _| task.id() == id && allowed.get());
    let request = change(id, 4, B);
    let denied = rejected(Denied::PermissionDenied);
    assert_eq!(
        a.execute_business(ACTOR, None, vec![request.clone()], &mut handler),
        Err(denied.clone())
    );
    allowed.set(true);
    handler.check(Direction::Execute, &request).unwrap();
    allowed.set(false);
    assert_eq!(
        handler.apply(Direction::Execute, &request).err(),
        Some(Denied::PermissionDenied)
    );
    state(&second, id, 4, A, TaskStatus::Proposed);
    allowed.set(true);
    a.execute_business(ACTOR, None, vec![request], &mut handler)
        .unwrap();
    allowed.set(false);
    let prior = a.undo_manager().clone();
    assert_eq!(a.undo_with(&mut handler), Err(denied.clone()));
    assert_eq!(a.undo_manager(), &prior);
    allowed.set(true);
    a.undo_with(&mut handler).unwrap();
    allowed.set(false);
    let prior = a.undo_manager().clone();
    assert_eq!(a.redo_with(&mut handler), Err(denied));
    assert_eq!(a.undo_manager(), &prior);
    state(&second, id, 6, A, TaskStatus::Proposed);
}

#[test]
fn concurrent_close_after_read_loses_no_update() {
    let (_dir, mut first, second, id) = shared();
    let second = RefCell::new(second);
    let mut a = canvas(id);
    let checked = Cell::new(false);
    let mut handler = first.assignment_history(|_, _, _| {
        if checked.replace(true) {
            second.borrow_mut().cancel(id, "closed").unwrap();
        }
        true
    });
    assert_eq!(
        a.execute_business(ACTOR, None, vec![change(id, 4, B)], &mut handler),
        Err(rejected(Denied::VersionConflict))
    );
    state(&second.borrow(), id, 5, A, TaskStatus::Cancelled);
    assert!(a.undo_manager().is_empty());
    assert!(a.undo_manager().pending_recovery().is_none());
}

#[test]
fn failed_layout_compensates_once_and_rebinds_previous_mixed_unit() {
    let (_dir, mut first, second, id) = shared();
    let mut a = canvas(id);
    let mut handler = first.assignment_history(allow);
    let unit = a
        .execute_business(
            ACTOR,
            Some(layout(&a, false)),
            vec![change(id, 4, B)],
            &mut handler,
        )
        .unwrap();
    let before = DocumentSnapshot::from_document(&a);
    assert!(matches!(
        a.execute_business(
            ACTOR,
            Some(layout(&a, true)),
            vec![change(id, 5, "third")],
            &mut handler
        ),
        Err(HistoryError::Canvas(_))
    ));
    state(&second, id, 7, B, TaskStatus::Proposed);
    assert_eq!(DocumentSnapshot::from_document(&a), before);
    assert_eq!(a.undo_manager().len(), 1);
    assert_eq!(a.undo_with(&mut handler), Ok(Some(unit)));
    state(&second, id, 8, A, TaskStatus::Proposed);
    assert_eq!(
        a.nodes().get(NODE).unwrap().transform,
        Transform2D::identity()
    );
    assert_eq!(a.redo_with(&mut handler), Ok(Some(unit)));
    state(&second, id, 9, B, TaskStatus::Proposed);
}

#[test]
fn compensation_respects_revocation_then_can_resume() {
    let (_dir, mut first, second, id) = shared();
    let mut a = canvas(id);
    let permitted = Cell::new(false);
    let mut handler =
        first.assignment_history(|direction, _, _| direction != Direction::Undo || permitted.get());
    assert_eq!(
        a.execute_business(
            ACTOR,
            Some(layout(&a, true)),
            vec![change(id, 4, B)],
            &mut handler
        ),
        Err(HistoryError::RecoveryRequired)
    );
    let pending = a.undo_manager().pending_recovery().unwrap();
    assert_eq!(
        pending.compensation_failure,
        Some((0, Denied::PermissionDenied))
    );
    assert_eq!(pending.outstanding(), &[0]);
    state(&second, id, 5, B, TaskStatus::Proposed);
    permitted.set(true);
    assert_eq!(a.retry_compensation(&mut handler), Ok(true));
    assert_eq!(a.retry_compensation(&mut handler), Ok(false));
    assert!(a.undo_manager().is_empty());
    state(&second, id, 6, A, TaskStatus::Proposed);
}

#[test]
fn concurrent_close_before_compensation_leaves_recovery_pending() {
    let (_dir, mut first, second, id) = shared();
    let second = RefCell::new(second);
    let mut a = canvas(id);
    let before = DocumentSnapshot::from_document(&a);
    let race = Cell::new(true);
    let mut handler = first.assignment_history(|direction, _, _| {
        if direction == Direction::Undo && race.replace(false) {
            second.borrow_mut().cancel(id, "closed").unwrap();
        }
        true
    });
    assert_eq!(
        a.execute_business(
            ACTOR,
            Some(layout(&a, true)),
            vec![change(id, 4, B)],
            &mut handler
        ),
        Err(HistoryError::RecoveryRequired)
    );
    let pending = a.undo_manager().pending_recovery().unwrap();
    assert_eq!(
        pending.compensation_failure,
        Some((0, Denied::VersionConflict))
    );
    assert!(matches!(pending.failure, HistoryError::Canvas(_)));
    assert_eq!(
        a.retry_compensation(&mut handler),
        Err(HistoryError::RecoveryRequired)
    );
    assert_eq!(
        a.undo_with(&mut handler),
        Err(HistoryError::RecoveryRequired)
    );
    assert!(a.undo_manager().is_empty());
    state(&second.borrow(), id, 6, B, TaskStatus::Cancelled);
    assert_eq!(DocumentSnapshot::from_document(&a), before);
}

#[test]
fn invalid_requests_and_no_changes_never_write_or_publish() {
    let (_dir, mut first, second, id) = shared();
    let mut a = canvas(id);
    let writes = first.repository().connection().total_changes();
    let valid = change(id, 4, B);
    let mut invalid = valid.clone();
    invalid.implementation += 1;
    let mut handler = first.assignment_history(allow);
    assert_eq!(
        handler.check(Direction::Execute, &invalid),
        Err(Denied::MissingHandler)
    );
    invalid = valid.clone();
    invalid.target = format!("company.task/{}", id.get().simple());
    assert_eq!(
        handler.check(Direction::Execute, &invalid),
        Err(Denied::Rejected)
    );
    for bytes in [
        b"".as_slice(),
        b"true",
        br#""""#,
        br#"" private-id""#,
        &[255],
    ] {
        let mut invalid = valid.clone();
        invalid.payload = bytes.to_vec();
        assert_eq!(
            handler.apply(Direction::Execute, &invalid).err(),
            Some(Denied::Rejected)
        );
    }
    assert_eq!(
        a.execute_business(ACTOR, None, vec![change(id, 4, A)], &mut handler),
        Err(rejected(Denied::Rejected))
    );
    assert!(a.undo_manager().is_empty());
    drop(handler);
    assert_eq!(first.repository().connection().total_changes(), writes);
    state(&second, id, 4, A, TaskStatus::Proposed);
}

#[test]
fn same_task_group_round_trips_unassigned_and_rebinds_each_receipt() {
    let (_dir, mut first, second, id) = shared();
    let mut a = canvas(id);
    let mut handler = first.assignment_history(allow);
    let clear = assignment_change(id, 4, None).unwrap();
    let unit = a
        .execute_business(ACTOR, None, vec![clear, change(id, 4, B)], &mut handler)
        .unwrap();
    state(&second, id, 6, B, TaskStatus::Proposed);
    assert_eq!(a.undo_with(&mut handler), Ok(Some(unit)));
    state(&second, id, 8, A, TaskStatus::Proposed);
    assert_eq!(a.redo_with(&mut handler), Ok(Some(unit)));
    state(&second, id, 10, B, TaskStatus::Proposed);
    a.execute_business(
        ACTOR,
        None,
        vec![assignment_change(id, 10, None).unwrap()],
        &mut handler,
    )
    .unwrap();
    assert!(second.get(id).unwrap().assignee_id().is_none());
    a.undo_with(&mut handler).unwrap();
    state(&second, id, 12, B, TaskStatus::Proposed);
}

#[test]
fn failed_sql_statement_rejects_without_exposing_sqlite_diagnostic() {
    let (_dir, mut first, second, id) = shared();
    first.repository().connection().execute_batch("CREATE TRIGGER fail_update BEFORE UPDATE ON company_tasks BEGIN SELECT RAISE(ABORT, 'private-sqlite'); END;").unwrap();
    let mut a = canvas(id);
    let error = a
        .execute_business(
            ACTOR,
            None,
            vec![change(id, 4, B)],
            &mut first.assignment_history(allow),
        )
        .unwrap_err();
    assert_eq!(error, rejected(Denied::Rejected));
    assert!(!format!("{error:?}").contains("private-"));
    assert!(a.undo_manager().pending_recovery().is_none());
    assert!(a.undo_manager().is_empty());
    state(&second, id, 4, A, TaskStatus::Proposed);
}

#[test]
fn failed_commit_is_unconfirmed_and_never_retried_blindly() {
    let (_dir, mut first, second, id) = shared();
    first.repository().connection().execute_batch("
        CREATE TABLE guard (id INTEGER PRIMARY KEY);
        CREATE TABLE dependent (id INTEGER REFERENCES guard(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER fail_commit AFTER UPDATE ON company_tasks BEGIN INSERT INTO dependent VALUES (1); END;
    ").unwrap();
    let mut a = canvas(id);
    let mut handler = first.assignment_history(allow);
    assert_eq!(
        a.execute_business(ACTOR, None, vec![change(id, 4, B)], &mut handler),
        Err(HistoryError::RecoveryRequired)
    );
    let pending = a.undo_manager().pending_recovery().unwrap();
    assert_eq!(pending.failure, rejected(Denied::Unconfirmed));
    assert!(!format!("{pending:?}").contains("private-"));
    assert_eq!(
        a.retry_compensation(&mut handler),
        Err(HistoryError::RecoveryRequired)
    );
    assert!(a.undo_manager().is_empty());
    state(&second, id, 4, A, TaskStatus::Proposed);
}

#[test]
fn sqlite_rejects_stale_and_inconsistent_revisions_on_both_paths() {
    let (_dir, mut first, mut second, id) = shared();
    let mut stale = first.get(id).unwrap();
    let missing = Task::new("missing", None, None, vec![]).unwrap();
    assert_eq!(
        first.repository_mut().update(missing, 0).unwrap_err().code,
        ErrorCode::ProjectNotFound
    );
    second.cancel(id, "closed").unwrap();
    stale.reassign(Some(employee(B))).unwrap();
    let error = first.repository_mut().update(stale, 4).unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleData);
    assert_eq!(error.fields["expected_revision"], "4");
    assert_eq!(error.fields["actual_revision"], "5");
    state(&second, id, 5, A, TaskStatus::Cancelled);
    first
        .repository()
        .connection()
        .execute("UPDATE company_tasks SET revision = 4", [])
        .unwrap();
    assert_eq!(
        second.get(id).unwrap_err().code,
        ErrorCode::ProjectCorrupted
    );
    assert_eq!(second.list().unwrap_err().code, ErrorCode::ProjectCorrupted);
    assert_eq!(
        first
            .assignment_history(allow)
            .apply(Direction::Execute, &change(id, 4, B))
            .err(),
        Some(Denied::Rejected)
    );
}

#[test]
fn completed_and_exhausted_tasks_cannot_be_reassigned() {
    let mut ledger = TaskLedger::new(SqliteTaskRepository::in_memory().unwrap());
    for (status, revision) in [
        (TaskStatus::Completed, 4),
        (TaskStatus::Ready, i64::MAX as u64),
    ] {
        let task = Task::new("fixture", None, Some(employee(A)), vec![]).unwrap();
        let id = task.id();
        let mut fixture = serde_json::to_value(task).unwrap();
        fixture["status"] = serde_json::json!(status);
        fixture["revision"] = serde_json::json!(revision);
        ledger
            .create(serde_json::from_value(fixture).unwrap())
            .unwrap();
        assert_eq!(
            ledger
                .assignment_history(allow)
                .apply(Direction::Execute, &change(id, revision, B))
                .err(),
            Some(Denied::Rejected)
        );
        state(&ledger, id, revision, A, status);
    }
}
