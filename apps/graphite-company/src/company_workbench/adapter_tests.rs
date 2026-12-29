//! Directed tests for the canvas task repository, roster adapter, and
//! workspace canvas engine adapter.

use graphite_company_model::{CanvasRef, CanvasResolver};
use pg_error::ErrorCode;
use pg_model::{
    Action, AttrValue, Attributes, CommandEngine, Decision, Document, DocumentId, NodeId, Policy,
    Principal, PrincipalKind,
};

use super::canvas_task_repository::CanvasTaskRepository;
use super::host::{CanvasEngines, CompanyWorkbenchHost, EngineMap, NoReviewerAuthority};
use super::ledger::{TaskLedger, TaskRepository};
use super::model::{DepartmentId, EmployeeId, TaskStatus};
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

/// A repository that injects a storage error on one update, to check the
/// business-outcome preservation path.
struct FailingTaskRepo {
    inner: CanvasTaskRepository,
    fail_next_update: bool,
}

impl TaskRepository for FailingTaskRepo {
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
                "simulated task canvas write failure",
            ));
        }
        self.inner.update(task, expected_revision)
    }
    fn list(&self) -> pg_error::AppResult<Vec<Task>> {
        self.inner.list()
    }
}

#[test]
fn task_repository_preserves_business_outcome_when_storage_fails() {
    use graphite_company_model::MemoryCanvasResolver;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("company_tasks.graphite");
    let mut ledger = TaskLedger::new(FailingTaskRepo {
        inner: CanvasTaskRepository::open(&path).unwrap(),
        fail_next_update: false,
    });
    let task = sample_task("business outcome", Some("工程研发部"));
    let id = task.id();
    ledger.create(task).unwrap();
    ledger.mark_ready(id).unwrap();

    let empty = MemoryCanvasResolver::new();
    assert_eq!(
        ledger.start(id, &empty).unwrap_err().code,
        ErrorCode::ProjectNotFound
    );
    assert_eq!(ledger.get(id).unwrap().status(), TaskStatus::Ready);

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
        TaskLedger::new(FailingTaskRepo {
            inner: CanvasTaskRepository::open(&path).unwrap(),
            fail_next_update: false,
        }),
        {
            let mut engines = EngineMap::new();
            engines.insert(engine);
            engines
        },
        NoReviewerAuthority,
    );
    host.start_task(id).unwrap();
    host.edit_document_markdown(doc_ref, "# 标题\n\n已编辑。\n", actor, None)
        .unwrap();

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
fn task_canvas_host_runs_full_task_flow_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("company_tasks.graphite");
    let mut engines = EngineMap::new();
    engines.insert(demo_engine(9101));
    let reference = sample_reference(9101, 9);
    add_sample_node(engines.get_mut(DocumentId::from_u128(9101)).unwrap(), 9);

    let id = {
        let mut engines = EngineMap::new();
        engines.insert(demo_engine(9101));
        add_sample_node(engines.get_mut(DocumentId::from_u128(9101)).unwrap(), 9);
        let mut host = CompanyWorkbenchHost::new(
            TaskLedger::new(CanvasTaskRepository::open(&path).unwrap()),
            engines,
            NoReviewerAuthority,
        );
        let task = Task::new(
            "canvas flow",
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
        TaskLedger::new(CanvasTaskRepository::open(&path).unwrap()),
        engines,
        NoReviewerAuthority,
    );
    host.mark_ready(id).unwrap();
    assert_eq!(host.get_task(id).unwrap().status(), TaskStatus::Ready);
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
