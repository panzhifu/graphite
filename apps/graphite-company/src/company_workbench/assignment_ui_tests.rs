use std::cell::Cell;

use super::*;
use crate::app_state::tests::test_state;
use crate::company_workbench::model::TaskStatus;
use pg_interaction::action_names;
use pg_model::{DocumentSnapshot, Point2D};

struct Permission(Rc<Cell<bool>>);
impl AssignmentAuthority for Permission {
    fn permits(
        &self,
        _: DocumentId,
        _: ActorId,
        _: HistoryDirection,
        _: &Task,
        _: Option<&EmployeeId>,
    ) -> bool {
        self.0.get()
    }
}

fn fixture() -> (
    tempfile::TempDir,
    AppState,
    TaskId,
    Rc<Cell<bool>>,
    EmployeeDirectory,
) {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let directory = EmployeeDirectory::open_at(&config).unwrap();
    let active = pg_employee::directory::EmployeeEdit {
        name: "Synthetic".into(),
        direction: String::new(),
        acting: None,
        manager_id: None,
        role_ids: Vec::new(),
        skills: Vec::new(),
    };
    directory
        .add_employee(
            &graphite_company_model::EmployeeId::parse("GH-9901").unwrap(),
            graphite_company_model::EmploymentStatus::Trial,
            None,
            &active,
        )
        .unwrap();
    let inactive = pg_employee::directory::EmployeeEdit {
        name: "Inactive".into(),
        ..active
    };
    directory
        .add_employee(
            &graphite_company_model::EmployeeId::parse("GH-9902").unwrap(),
            graphite_company_model::EmploymentStatus::Departed,
            None,
            &inactive,
        )
        .unwrap();
    let mut state = test_state();
    state.open_scratch_canvas();
    let repository = CanvasTaskRepository::open(root.path().join("test_tasks.graphite")).unwrap();
    let mut desk = Desk::new(repository).unwrap();
    let id = desk
        .host
        .create_task(Task::new("Synthetic", None, None, vec![]).unwrap())
        .unwrap()
        .id();
    desk.refresh();
    *state.company.desk.borrow_mut() = Some(desk);
    let permit = Rc::new(Cell::new(true));
    state.set_assignment_session(Some(AssignmentSession {
        directory: directory.clone(),
        authority: Box::new(Permission(permit.clone())),
    }));
    (root, state, id, permit, directory)
}

fn assign(state: &mut AppState, id: TaskId, revision: u64, to: &str) -> AppResult<()> {
    let access = state.company.clone();
    let mut slot = access.desk.borrow_mut();
    let desk = slot.as_mut().unwrap();
    let result = desk.assign(state, id, revision, Some(&EmployeeId::new(to)?));
    desk.refresh();
    result.map(|_| ())
}

fn shown(state: &AppState) -> Task {
    state.company.desk.borrow().as_ref().unwrap().tasks[0].clone()
}

#[test]
fn live_canvas_and_shortcuts_share_one_cursor_across_tab_switches() {
    let (_home, mut state, id, _, _) = fixture();
    let tab = state.active_tab;
    state.dirty = false;
    let before = DocumentSnapshot::from_document(&state.engine);
    assign(&mut state, id, 0, "GH-9901").unwrap();
    assert_eq!(shown(&state).revision(), 1);
    assert_eq!(state.engine.undo_manager().len(), 1);
    assert_eq!(DocumentSnapshot::from_document(&state.engine), before);
    let preview = Desk::preview(&state).unwrap();
    assert!(preview.undo_manager().is_empty());
    assert_eq!(preview.id, state.engine.id);
    assert!(!state.undo());
    assert_eq!(shown(&state).revision(), 1);
    state.open_scratch_canvas();
    state.run_action(action_names::UNDO);
    assert_eq!(shown(&state).revision(), 1);
    state.switch_tab(tab);
    state.run_action(action_names::UNDO);
    assert_eq!(shown(&state).revision(), 2);
    assert!(shown(&state).assignee_id().is_none());
    state.run_action(action_names::REDO);
    assert_eq!(shown(&state).revision(), 3);
    assert!(!state.dirty);
    state.create_default_shape_at(Point2D::ORIGIN);
    state.dirty = false;
    state.run_action(action_names::UNDO);
    assert!(state.dirty);
    assert_eq!(shown(&state).revision(), 3);
    assert_eq!(state.engine.undo_manager().len(), 1);
}

#[test]
fn no_implicit_access_from_local_actor_or_roster_and_revocation_applies_on_replay() {
    let (_home, mut state, id, permit, _) = fixture();
    for invalid in ["God", "GH-9902", "GH-9999"] {
        assert_eq!(
            assign(&mut state, id, 0, invalid).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
    }
    permit.set(false);
    assert_eq!(
        assign(&mut state, id, 0, "GH-9901").unwrap_err().code,
        ErrorCode::PermissionDenied
    );
    assert!(state.engine.undo_manager().is_empty());
    permit.set(true);
    assign(&mut state, id, 0, "GH-9901").unwrap();
    let peer = state.fork_for_pane(state.actor);
    peer.set_assignment_session(None);
    state.run_action(action_names::UNDO);
    assert_eq!(
        state.edit_error.as_ref().unwrap().code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(shown(&state).revision(), 1);
    assert_eq!(state.engine.undo_manager().len(), 1);
    assert_eq!(
        assign(&mut state, id, 1, "GH-9901").unwrap_err().code,
        ErrorCode::PermissionDenied
    );
}

#[test]
fn conflict_refreshes_selected_row_and_preserves_history() {
    let (home, mut state, id, _, _) = fixture();
    let mut other = TaskLedger::new(
        CanvasTaskRepository::open(home.path().join("test_tasks.graphite")).unwrap(),
    );
    assign(&mut state, id, 0, "GH-9901").unwrap();
    assert_eq!(other.get(id).unwrap().revision(), 1);
    other.cancel(id, "closed").unwrap();
    let prior = state.engine.undo_manager().clone();
    state.run_action(action_names::UNDO);
    assert_eq!(state.engine.undo_manager(), &prior);
    assert_eq!(shown(&state).revision(), 2);
    assert_eq!(shown(&state).status(), TaskStatus::Cancelled);
    assert_eq!(
        state.edit_error.as_ref().unwrap().code,
        ErrorCode::StaleData
    );
    assert!(
        state
            .company
            .desk
            .borrow()
            .as_ref()
            .unwrap()
            .notice
            .contains("历史位置未变")
    );
}

#[test]
fn unassign_and_replay_recheck_current_appointment() {
    let (_home, mut state, id, _, directory) = fixture();
    assign(&mut state, id, 0, "GH-9901").unwrap();
    let access = state.company.clone();
    {
        let mut slot = access.desk.borrow_mut();
        let desk = slot.as_mut().unwrap();
        desk.assign(&mut state, id, 1, None).unwrap();
        desk.refresh();
    }
    assert!(shown(&state).assignee_id().is_none());
    assert!(state.replay_ui(false).unwrap());
    assert_eq!(shown(&state).revision(), 3);
    assert!(state.replay_ui(false).unwrap());
    assert_eq!(shown(&state).revision(), 4);
    let cursor = state.engine.undo_manager().clone();
    let employee = graphite_company_model::EmployeeId::parse("GH-9901").unwrap();
    let binding = directory.employee_binding(&employee).unwrap();
    directory
        .remove_employee(&employee, binding.version)
        .unwrap();
    assert_eq!(
        state.replay_ui(true).unwrap_err().code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(state.engine.undo_manager(), &cursor);
    assert_eq!(shown(&state).revision(), 4);
    assert!(shown(&state).assignee_id().is_none());
}

#[test]
fn stale_panel_revision_and_inactive_canvas_do_not_write() {
    let (home, mut state, id, _, _) = fixture();
    state.show_welcome = true;
    assert_eq!(
        assign(&mut state, id, 0, "GH-9901").unwrap_err().code,
        ErrorCode::NoOpenCanvas
    );
    state.show_welcome = false;
    let mut other = TaskLedger::new(
        CanvasTaskRepository::open(home.path().join("test_tasks.graphite")).unwrap(),
    );
    other.block(id, "test").unwrap();
    assert_eq!(
        assign(&mut state, id, 0, "GH-9901").unwrap_err().code,
        ErrorCode::StaleData
    );
    assert!(state.engine.undo_manager().is_empty());
    assert_eq!(shown(&state).revision(), 1);
    assert_eq!(shown(&state).status(), TaskStatus::Blocked);
    assert!(shown(&state).assignee_id().is_none());
}
