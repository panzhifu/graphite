//! Directed tests for the SQLite task repository, roster adapter, and
//! workspace canvas engine adapter.

use graphite_company_model::{CanvasRef, CanvasResolver};
use pg_error::ErrorCode;
use pg_model::{
    Action, AttrValue, Attributes, CommandEngine, Decision, Document, DocumentId, NodeId, Policy,
    Principal, PrincipalKind,
};

use super::host::{CanvasEngines, CompanyWorkbenchHost, EngineMap, RosterReviewerAuthority};
use super::ledger::{MemoryTaskRepository, TaskLedger, TaskRepository};
use super::model::{DepartmentId, EmployeeId, ReviewOutcome, ReviewerAuthority, TaskStatus};
use super::roster_adapter::{TomlRoster, departments, roster_authority, verify_reviewer};
use super::sqlite_task_repository::SqliteTaskRepository;
use super::task::Task;
use super::workspace_canvas_engines::{CachedWorkspaceCanvasEngines, from_app_state};

fn sample_task(title: &str, department: Option<&str>) -> Task {
    Task::new(
        title,
        department.map(|name| DepartmentId::new(name).unwrap()),
        Some(EmployeeId::new("GH-0004").unwrap()),
        vec![sample_reference(9105, 9)],
    )
    .unwrap()
}

fn sample_reference(canvas: u128, node: u128) -> CanvasRef {
    CanvasRef {
        canvas_id: DocumentId::from_u128(canvas),
        node_id: NodeId::from_u128(node),
    }
}

fn add_sample_node(engine: &mut CommandEngine, node: u128) {
    use pg_model::{Command, EventId, ResolvedCommand, Transaction, TransactionId, Transform2D};
    let actor = pg_model::ActorId::from_u128(1);
    let tx = TransactionId::new();
    let revision = engine.revision_for(actor);
    let content_revision = engine.revision_for(actor);
    let id = NodeId::from_u128(node);
    engine
        .submit(Transaction::new(
            tx,
            actor,
            vec![
                Command::new(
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
                Command::new(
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

fn roster_fixture() -> &'static str {
    r#"
[[roles]]
id = "engineering"
department = "工程研发部"
title = "负责人"

[[roles]]
id = "task-system-dev"
department = "工程研发部"
title = "任务系统开发工程师"

[[roles]]
id = "org-development"
department = "组织发展部"
title = "技能管理专员"

[[employees]]
id = "GH-0001"
name = "林知夏"
kind = "AI"

[[employees]]
id = "GH-0002"
name = "陈舟"
kind = "AI"

[[employees]]
id = "GH-0003"
name = "周启明"
kind = "AI"

[[employees]]
id = "GH-0004"
name = "沈书航"
kind = "AI"

[[appointments]]
employee_id = "GH-0002"
role = "engineering"
status = "trial"

[[appointments]]
employee_id = "GH-0004"
role = "task-system-dev"
status = "trial"

[[appointments]]
employee_id = "GH-0001"
role = "org-development"
status = "active"

[[appointments]]
employee_id = "GH-0003"
role = "engineering"
status = "departed"
end_date = 2026-01-01
"#
}

fn demo_engine(canvas: u128) -> CommandEngine {
    let actor = pg_model::ActorId::from_u128(1);
    let mut document = Document::new(DocumentId::from_u128(canvas));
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
    CommandEngine::new(document)
}

/// A repository that persists through SQLite but injects a storage error on
/// one update, to check the business-outcome preservation path.
struct FailingSqliteRepo {
    inner: SqliteTaskRepository,
    fail_next_update: bool,
}

impl TaskRepository for FailingSqliteRepo {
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
                ErrorCode::StorageIoError,
                "simulated SQLite write failure",
            ));
        }
        self.inner.update(task, expected_revision)
    }
    fn list(&self) -> pg_error::AppResult<Vec<Task>> {
        self.inner.list()
    }
}

#[test]
fn sqlite_repository_round_trip_and_list_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("company_tasks.db");
    let (first, second) = (
        sample_task("first", Some("工程研发部")),
        sample_task("second", None),
    );
    let first_id = first.id();
    let second_id = second.id();

    {
        let mut repo = SqliteTaskRepository::open(&path).unwrap();
        repo.insert(first).unwrap();
        repo.insert(second).unwrap();
    }
    {
        let repo = SqliteTaskRepository::open(&path).unwrap();
        assert_eq!(repo.get(first_id).unwrap().title(), "first");
        assert_eq!(repo.get(second_id).unwrap().title(), "second");
        assert_eq!(repo.list().unwrap().len(), 2);
    }
}

#[test]
fn sqlite_repository_enforces_cas_and_preserves_error_fields() {
    let mut repo = SqliteTaskRepository::in_memory().unwrap();
    let task = sample_task("cas", Some("工程研发部"));
    let id = task.id();
    repo.insert(task.clone()).unwrap();
    assert_eq!(
        repo.insert(task.clone()).unwrap_err().code,
        ErrorCode::InvalidArgument
    );

    let mut winner = repo.get(id).unwrap();
    winner.mark_ready().unwrap();
    repo.update(winner, 0).unwrap();

    let mut stale = repo.get(id).unwrap();
    stale
        .record_ai_suggestion(super::model::AiSuggestion {
            advisor_id: EmployeeId::new("GH-0001").unwrap(),
            rationale: "stale writer".to_owned(),
        })
        .unwrap();
    let conflict = repo.update(stale.clone(), 0).unwrap_err();
    assert_eq!(conflict.code, ErrorCode::StaleData);
    assert_eq!(conflict.fields["task_id"], id.to_string());
    assert_eq!(conflict.fields["expected_revision"], "0");
    assert_eq!(conflict.fields["actual_revision"], "1");
    assert_eq!(repo.get(id).unwrap().status(), TaskStatus::Ready);

    let missing = sample_task("missing", None);
    assert_eq!(
        repo.update(missing, 0).unwrap_err().code,
        ErrorCode::ProjectNotFound
    );
}

#[test]
fn sqlite_repository_preserves_business_outcome_when_storage_fails() {
    use graphite_company_model::MemoryCanvasResolver;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("outcome.db");
    let mut ledger = TaskLedger::new(FailingSqliteRepo {
        inner: SqliteTaskRepository::open(&path).unwrap(),
        fail_next_update: false,
    });
    let task = sample_task("business outcome", Some("工程研发部"));
    let id = task.id();
    ledger.create(task).unwrap();
    ledger.mark_ready(id).unwrap();

    // Use an empty resolver so `start` cannot pin the baseline; a
    // `ProjectNotFound` business error is produced with no mutation, so we
    // instead drive a real mutation + business error via `propose_completion`.
    let empty = MemoryCanvasResolver::new();
    assert_eq!(
        ledger.start(id, &empty).unwrap_err().code,
        ErrorCode::ProjectNotFound
    );
    assert_eq!(ledger.get(id).unwrap().status(), TaskStatus::Ready);

    // Prepare a real document for the task, start it with a valid resolver,
    // then remove the canvas from the resolver to force a mid-proposal error
    // that mutates the task into Blocked with partial diffs.
    let mut document = Document::new(DocumentId::from_u128(9105));
    let actor = pg_model::ActorId::from_u128(1);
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
    let mut engine = CommandEngine::new(document);
    add_sample_node(&mut engine, 9);
    let doc_ref = sample_reference(9105, 9);
    let mut host = CompanyWorkbenchHost::new(
        TaskLedger::new(FailingSqliteRepo {
            inner: SqliteTaskRepository::open(&path).unwrap(),
            fail_next_update: false,
        }),
        {
            let mut engines = EngineMap::new();
            engines.insert(engine);
            engines
        },
        roster_authority(TomlRoster::from_toml(roster_fixture()).unwrap()),
    );
    host.start_task(id).unwrap();
    host.edit_document_markdown(doc_ref, "# 标题\n\n已编辑。\n", actor, None)
        .unwrap();

    // Force the CAS save to fail while a missing canvas produces a business
    // error after mutating the task into Blocked. The storage error must
    // preserve the business outcome code and message.
    host.ledger_mut().repository_mut().fail_next_update = true;
    let resolver = FailingResolver;
    let error = host
        .ledger_mut()
        .propose_completion(id, &resolver)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::StorageIoError);
    assert_eq!(
        error.fields["business_outcome_code"],
        ErrorCode::ProjectNotFound.as_str()
    );
    assert!(error.fields.contains_key("business_outcome_message"));
}

/// Resolver with no loaded canvases: every pin lookup fails.
struct FailingResolver;

impl CanvasResolver for FailingResolver {
    fn resolve(&self, _canvas_id: DocumentId) -> pg_error::AppResult<&Document> {
        Err(pg_error::AppError::new(
            ErrorCode::ProjectNotFound,
            "canvas is not loaded for pin check",
        ))
    }
}

#[test]
fn sqlite_host_runs_full_task_flow_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workbench.db");
    let roster = TomlRoster::from_toml(roster_fixture()).unwrap();
    let mut engines = EngineMap::new();
    engines.insert(demo_engine(9101));
    let reference = sample_reference(9101, 9);
    add_sample_node(engines.get_mut(DocumentId::from_u128(9101)).unwrap(), 9);

    let id = {
        let host = CompanyWorkbenchHost::new(
            TaskLedger::new(SqliteTaskRepository::open(&path).unwrap()),
            engines,
            roster_authority(roster.clone()),
        );
        drop(host);
        // Build again with task inserted to exercise persistence.
        let mut engines = EngineMap::new();
        engines.insert(demo_engine(9101));
        add_sample_node(engines.get_mut(DocumentId::from_u128(9101)).unwrap(), 9);
        let mut host = CompanyWorkbenchHost::new(
            TaskLedger::new(SqliteTaskRepository::open(&path).unwrap()),
            engines,
            roster_authority(roster.clone()),
        );
        let task = Task::new(
            "sqlite flow",
            Some(DepartmentId::new("工程研发部").unwrap()),
            Some(EmployeeId::new("GH-0004").unwrap()),
            vec![reference],
        )
        .unwrap();
        let id = task.id();
        host.create_task(task).unwrap();
        id
    };

    let mut engines = EngineMap::new();
    engines.insert(demo_engine(9101));
    add_sample_node(engines.get_mut(DocumentId::from_u128(9101)).unwrap(), 9);
    let mut host = CompanyWorkbenchHost::new(
        TaskLedger::new(SqliteTaskRepository::open(&path).unwrap()),
        engines,
        roster_authority(roster),
    );
    host.mark_ready(id).unwrap();
    assert_eq!(host.get_task(id).unwrap().status(), TaskStatus::Ready);
}

#[test]
fn toml_roster_authorizes_only_active_or_trial_supervisors() {
    let roster = TomlRoster::from_toml(roster_fixture()).unwrap();
    assert!(roster.is_employee(&EmployeeId::new("GH-0004").unwrap()));
    assert!(!roster.is_employee(&EmployeeId::new("GH-9999").unwrap()));
    assert_eq!(departments(&roster).len(), 2);
    let dept = DepartmentId::new("工程研发部").unwrap();
    let other = DepartmentId::new("组织发展部").unwrap();

    let authority = roster_authority(roster.clone());
    let supervisor = EmployeeId::new("GH-0002").unwrap();
    let auth = authority.authorize(&supervisor, Some(&dept)).unwrap();
    assert_eq!(
        auth.kind(),
        super::model::ReviewerKind::DepartmentSupervisor
    );
    assert_eq!(auth.department_id(), Some(&dept));
    assert_eq!(
        authority
            .authorize(&supervisor, Some(&other))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        authority.authorize(&supervisor, None).unwrap_err().code,
        ErrorCode::PermissionDenied
    );

    let god = EmployeeId::god();
    assert_eq!(
        authority.authorize(&god, None).unwrap().kind(),
        super::model::ReviewerKind::God
    );
    assert_eq!(
        authority
            .authorize(&EmployeeId::new("GH-0004").unwrap(), Some(&dept))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        authority
            .authorize(&EmployeeId::new("GH-0003").unwrap(), Some(&dept))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied,
        "departed appointment must not confer authority"
    );
    assert_eq!(
        verify_reviewer(&roster, &EmployeeId::new("GH-9999").unwrap(), Some(&dept))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        TomlRoster::from_toml("not valid toml = =")
            .unwrap_err()
            .code,
        ErrorCode::InvalidFile
    );
}

#[test]
fn toml_roster_authority_drives_host_review_decision() {
    let roster = TomlRoster::from_toml(roster_fixture()).unwrap();
    let mut engines = EngineMap::new();
    engines.insert(demo_engine(9201));
    add_sample_node(engines.get_mut(DocumentId::from_u128(9201)).unwrap(), 9);
    let mut host = CompanyWorkbenchHost::new(
        TaskLedger::new(MemoryTaskRepository::new()),
        engines,
        RosterReviewerAuthority::new(roster),
    );
    let reference = sample_reference(9201, 9);
    let task = Task::new(
        "roster review",
        Some(DepartmentId::new("工程研发部").unwrap()),
        Some(EmployeeId::new("GH-0004").unwrap()),
        vec![reference],
    )
    .unwrap();
    let id = task.id();
    host.create_task(task).unwrap();
    host.mark_ready(id).unwrap();
    host.start_task(id).unwrap();
    host.edit_document_markdown(
        reference,
        "# 标题\n\n已编辑。\n",
        pg_model::ActorId::from_u128(1),
        None,
    )
    .unwrap();
    host.propose_completion(id).unwrap();
    assert_eq!(
        host.apply_review(
            id,
            &EmployeeId::new("GH-0001").unwrap(),
            ReviewOutcome::Accepted,
            None
        )
        .unwrap_err()
        .code,
        ErrorCode::PermissionDenied
    );
    host.apply_review(
        id,
        &EmployeeId::new("GH-0002").unwrap(),
        ReviewOutcome::Accepted,
        None,
    )
    .unwrap();
    assert_eq!(host.get_task(id).unwrap().status(), TaskStatus::Completed);
}

#[test]
fn workspace_canvas_engines_exposes_open_app_state_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::app_state::AppState::new_with_store(
        pg_storage::SqliteProjectStore::open(dir.path().join("ignored.db"), dir.path()).unwrap(),
    );
    let mut engines = CachedWorkspaceCanvasEngines::new();
    engines.refresh(|| super::workspace_canvas_engines::collect_app_state_engines(&state));
    assert_eq!(engines.open_canvas_count(), 1);
    let active_id = state.engine.document().id;
    assert_eq!(engines.find_open_canvas(active_id), Some(active_id));
    assert!(engines.engine(active_id).is_ok());
    assert!(engines.engine_mut(active_id).is_ok());
    assert_eq!(
        engines
            .engine(DocumentId::from_u128(999_999))
            .unwrap_err()
            .code,
        ErrorCode::ProjectNotFound
    );

    // Test-only multi-tab path is cfg(test) in AppState; use direct cache
    // insertion to verify multi-canvas registration.
    let other = demo_engine(9302);
    let other_id = other.document().id;
    engines.insert(other);
    assert_eq!(engines.open_canvas_count(), 2);
    assert_eq!(engines.find_open_canvas(other_id), Some(other_id));

    let from_state = from_app_state(&state);
    assert_eq!(from_state.open_canvas_count(), 1);
    assert_eq!(from_state.resolve(active_id).unwrap().id, active_id);
    assert_eq!(
        super::workspace_canvas_engines::open_canvas_ids(&from_state).len(),
        1
    );
}
