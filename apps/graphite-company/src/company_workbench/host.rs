//! Host wiring for the company workbench.
//!
//! `CompanyWorkbenchHost` composes the ledger, reviewer authority, and
//! multi-canvas engine access behind one reusable boundary so UI code
//! never touches `Document` directly. It deliberately does NOT build a
//! second canvas index or persistence store: engines stay owned by the
//! real host (workspace/app state) and are lent to the workbench through
//! the [`CanvasEngines`] trait. Real implementations can back that trait
//! with a `HashMap<DocumentId, CommandEngine>`, the workspace tabs, or a
//! closure; tests here use a `HashMap`.
//!
//! Borrow model: `CanvasEngines` lends engines immutably for pins/resolver
//! reads and mutably for edits (which still go through
//! [`DocumentWorkbenchService`] -> `CommandEngine::submit`). Ledger
//! transitions run against a resolver view that snapshots the borrowed
//! documents for the duration of one call, then the mutated task is
//! CAS-saved. Cross-canvas atomicity is NOT claimed: a submit failure on
//! one canvas leaves earlier canvases edited and the task Blocked with
//! partial diffs recorded (see `ledger::TaskLedger::propose_completion`).

use std::collections::BTreeMap;

use graphite_company_model::{CanvasRef, CanvasResolver, PinStatus, PinnedDocState};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{ActorId, CommandEngine, Document, DocumentId, Transform2D};

use super::document_adapter::{DocumentWorkbenchService, default_document_transform};
use super::ledger::{TaskLedger, TaskRepository};
use super::model::{
    AiSuggestion, DepartmentId, EmployeeId, ReviewAuthorization, ReviewOutcome, ReviewerAuthority,
    ReviewerKind, TaskId,
};
use super::task::Task;

/// Host-owned multi-canvas engine access.
///
/// Implementations borrow/clone already-loaded documents from the host's
/// existing store; this trait is the only coupling between the workbench
/// and the workspace. `resolve` must reject a canvas the host does not
/// have open (never a mismatched document), and lend methods validate
/// `CanvasRef` scope.
pub trait CanvasEngines {
    fn resolve(&self, canvas_id: DocumentId) -> AppResult<Document>;
    fn engine(&self, canvas_id: DocumentId) -> AppResult<&CommandEngine>;
    fn engine_mut(&mut self, canvas_id: DocumentId) -> AppResult<&mut CommandEngine>;
}

/// [`CanvasEngines`] over an owned `HashMap<DocumentId, CommandEngine>`.
///
/// This is the test/simple-host backing; the real workspace supplies its
/// own implementation over its tabs without copying documents here.
#[derive(Default)]
pub struct EngineMap {
    engines: BTreeMap<DocumentId, CommandEngine>,
}

impl EngineMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, engine: CommandEngine) -> Option<CommandEngine> {
        self.engines.insert(engine.document().id, engine)
    }

    pub fn get(&self, canvas_id: DocumentId) -> Option<&CommandEngine> {
        self.engines.get(&canvas_id)
    }

    pub fn get_mut(&mut self, canvas_id: DocumentId) -> Option<&mut CommandEngine> {
        self.engines.get_mut(&canvas_id)
    }

    pub fn len(&self) -> usize {
        self.engines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.engines.is_empty()
    }

    pub fn iter(&self) -> std::collections::btree_map::Iter<'_, DocumentId, CommandEngine> {
        self.engines.iter()
    }
}

impl CanvasEngines for EngineMap {
    fn resolve(&self, canvas_id: DocumentId) -> AppResult<Document> {
        self.engines
            .get(&canvas_id)
            .map(|engine| engine.document().clone())
            .ok_or_else(|| not_loaded(canvas_id))
    }

    fn engine(&self, canvas_id: DocumentId) -> AppResult<&CommandEngine> {
        self.engines
            .get(&canvas_id)
            .ok_or_else(|| not_loaded(canvas_id))
    }

    fn engine_mut(&mut self, canvas_id: DocumentId) -> AppResult<&mut CommandEngine> {
        self.engines
            .get_mut(&canvas_id)
            .ok_or_else(|| not_loaded(canvas_id))
    }
}

fn not_loaded(canvas_id: DocumentId) -> AppError {
    AppError::new(
        ErrorCode::ProjectNotFound,
        format!("canvas {canvas_id} is not loaded in the workbench host"),
    )
    .with_field("canvas_id", canvas_id.to_string())
}

fn wrong_canvas(expected: DocumentId, actual: DocumentId) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        "document reference belongs to a different canvas than the resolved engine",
    )
    .with_field("expected_canvas_id", expected.to_string())
    .with_field("actual_canvas_id", actual.to_string())
}

/// Roster lookup the host must supply to mint reviewer authorizations.
///
/// `is_department_supervisor` answers from the company/roster source of
/// truth; unknown employees and unknown departments must return false
/// (authorization is refused, never guessed).
pub trait RosterLookup {
    fn is_department_supervisor(
        &self,
        employee_id: &EmployeeId,
        department_id: &DepartmentId,
    ) -> bool;
    fn is_god(&self, employee_id: &EmployeeId) -> bool;
}

/// [`ReviewerAuthority`] backed by a [`RosterLookup`].
///
/// God minting stays a trusted host decision: it succeeds only when the
/// roster lookup confirms the God identity. Department supervisors are
/// minted only for the task's own department. Everything else is denied.
pub struct RosterReviewerAuthority<R> {
    roster: R,
}

impl<R: RosterLookup> RosterReviewerAuthority<R> {
    pub fn new(roster: R) -> Self {
        Self { roster }
    }
}

impl<R: RosterLookup> ReviewerAuthority for RosterReviewerAuthority<R> {
    fn authorize(
        &self,
        reviewer_id: &EmployeeId,
        task_department: Option<&DepartmentId>,
    ) -> AppResult<ReviewAuthorization> {
        if self.roster.is_god(reviewer_id) {
            return Ok(ReviewAuthorization::mint(
                reviewer_id.clone(),
                ReviewerKind::God,
                None,
            ));
        }
        let department = task_department.ok_or_else(|| {
            AppError::new(
                ErrorCode::PermissionDenied,
                "task has no department; no department supervisor can review it",
            )
            .with_field("reviewer_id", reviewer_id.to_string())
        })?;
        if !self
            .roster
            .is_department_supervisor(reviewer_id, department)
        {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                "reviewer is not a verified supervisor of the task department",
            )
            .with_field("reviewer_id", reviewer_id.to_string())
            .with_field("department_id", department.to_string()));
        }
        Ok(ReviewAuthorization::mint(
            reviewer_id.clone(),
            ReviewerKind::DepartmentSupervisor,
            Some(department.clone()),
        ))
    }
}

/// Reviewer authority used until a dedicated review-permission feature exists.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoReviewerAuthority;

impl ReviewerAuthority for NoReviewerAuthority {
    fn authorize(
        &self,
        _reviewer_id: &EmployeeId,
        _task_department: Option<&DepartmentId>,
    ) -> AppResult<ReviewAuthorization> {
        Err(AppError::new(
            ErrorCode::PermissionDenied,
            "审阅权限尚未配置",
        ))
    }
}

/// Composed workbench service used by UI/host code.
///
/// Owns the ledger; borrows canvas engines and reviewer authority from
/// the host through the traits above. UI only calls these methods and
/// never needs a `Document` reference.
pub struct CompanyWorkbenchHost<R, E, A>
where
    R: TaskRepository,
    E: CanvasEngines,
    A: ReviewerAuthority,
{
    ledger: TaskLedger<R>,
    engines: E,
    authority: A,
}

impl<R, E, A> CompanyWorkbenchHost<R, E, A>
where
    R: TaskRepository,
    E: CanvasEngines,
    A: ReviewerAuthority,
{
    pub fn new(ledger: TaskLedger<R>, engines: E, authority: A) -> Self {
        Self {
            ledger,
            engines,
            authority,
        }
    }

    pub fn ledger(&self) -> &TaskLedger<R> {
        &self.ledger
    }

    pub fn ledger_mut(&mut self) -> &mut TaskLedger<R> {
        &mut self.ledger
    }

    pub fn engines(&self) -> &E {
        &self.engines
    }

    pub fn engines_mut(&mut self) -> &mut E {
        &mut self.engines
    }

    pub fn create_task(&mut self, task: Task) -> AppResult<Task> {
        self.ledger.create(task)
    }

    pub fn get_task(&self, id: TaskId) -> AppResult<Task> {
        self.ledger.get(id)
    }

    pub fn list_tasks(&self) -> AppResult<Vec<Task>> {
        self.ledger.list()
    }

    pub fn mark_ready(&mut self, id: TaskId) -> AppResult<Task> {
        self.ledger.mark_ready(id)
    }

    /// Start after pinning every referenced document across its canvas.
    /// Any wrong/missing canvas or node aborts before the task changes.
    pub fn start_task(&mut self, id: TaskId) -> AppResult<Task> {
        let resolver = self.resolver_for_task(id)?;
        self.ledger.start(id, &resolver)
    }

    /// Pin one document through its own canvas engine.
    pub fn pin_document(&self, reference: CanvasRef) -> AppResult<PinnedDocState> {
        let engine = self.engines.engine(reference.canvas_id)?;
        let actual = engine.document().id;
        if actual != reference.canvas_id {
            return Err(wrong_canvas(reference.canvas_id, actual));
        }
        DocumentWorkbenchService::pin(engine, reference)
    }

    /// Recheck a document reference against a stored baseline pin.
    pub fn recheck_document(&self, id: TaskId, reference: CanvasRef) -> AppResult<PinStatus> {
        let task = self.ledger.get(id)?;
        let engine = self.engines.engine(reference.canvas_id)?;
        let baseline = task
            .baseline_pins()
            .iter()
            .find(|pin| pin.reference == reference)
            .ok_or_else(|| {
                AppError::new(
                    ErrorCode::InvalidArgument,
                    "document is not part of this task baseline",
                )
                .with_field("task_id", id.to_string())
                .with_field("canvas_id", reference.canvas_id.to_string())
                .with_field("node_id", reference.node_id.to_string())
            })?;
        DocumentWorkbenchService::recheck(engine, reference, baseline)
    }

    /// Create the document node if missing, then import Markdown body
    /// through the engine. Caller supplies the acting `ActorId`.
    pub fn edit_document_markdown(
        &mut self,
        reference: CanvasRef,
        markdown: &str,
        actor: ActorId,
        expected_version: Option<u64>,
    ) -> AppResult<CanvasRef> {
        let engine = self.engines.engine_mut(reference.canvas_id)?;
        let actual = engine.document().id;
        if actual != reference.canvas_id {
            return Err(wrong_canvas(reference.canvas_id, actual));
        }
        DocumentWorkbenchService::import_markdown(
            engine,
            reference,
            markdown,
            actor,
            expected_version,
            default_document_transform(),
        )
    }

    /// Ensure a document node exists on its canvas (no content written).
    pub fn ensure_document_node(
        &mut self,
        reference: CanvasRef,
        actor: ActorId,
        transform: Transform2D,
    ) -> AppResult<CanvasRef> {
        let engine = self.engines.engine_mut(reference.canvas_id)?;
        let actual = engine.document().id;
        if actual != reference.canvas_id {
            return Err(wrong_canvas(reference.canvas_id, actual));
        }
        if engine.document().nodes().get(reference.node_id).is_some() {
            return Ok(reference);
        }
        DocumentWorkbenchService::create_document_node(engine, reference, actor, transform)
    }

    /// Export a document node's Markdown through its canvas engine.
    pub fn export_document_markdown(&self, reference: CanvasRef) -> AppResult<String> {
        let engine = self.engines.engine(reference.canvas_id)?;
        let actual = engine.document().id;
        if actual != reference.canvas_id {
            return Err(wrong_canvas(reference.canvas_id, actual));
        }
        DocumentWorkbenchService::export_markdown(engine, reference)
    }

    /// Propose completion only if at least one document changed since
    /// its baseline pin. Cross-canvas failures block the task.
    pub fn propose_completion(&mut self, id: TaskId) -> AppResult<Task> {
        let resolver = self.resolver_for_task(id)?;
        self.ledger.propose_completion(id, &resolver)
    }

    /// Authorize the reviewer through the host authority, then apply.
    /// Authorization failure never mutates the task.
    pub fn apply_review(
        &mut self,
        id: TaskId,
        reviewer_id: &EmployeeId,
        outcome: ReviewOutcome,
        comment: Option<String>,
    ) -> AppResult<Task> {
        let task = self.ledger.get(id)?;
        let authorization = self
            .authority
            .authorize(reviewer_id, task.department_id())?;
        let resolver = self.resolver_for_task(id)?;
        self.ledger
            .apply_review(id, &authorization, outcome, comment, &resolver)
    }

    /// Record an AI suggestion. Advisory only; never completes a task.
    pub fn record_ai_suggestion(
        &mut self,
        id: TaskId,
        suggestion: AiSuggestion,
    ) -> AppResult<Task> {
        self.ledger.record_ai_suggestion(id, suggestion)
    }

    pub fn block_task(&mut self, id: TaskId, reason: impl Into<String>) -> AppResult<Task> {
        self.ledger.block(id, reason)
    }

    pub fn resume_task(&mut self, id: TaskId) -> AppResult<Task> {
        self.ledger.resume(id)
    }

    /// Cancel a non-terminal task.
    pub fn cancel_task(&mut self, id: TaskId, reason: impl Into<String>) -> AppResult<Task> {
        self.ledger.cancel(id, reason)
    }

    /// Revoke completion by returning a Completed task to Blocked for
    /// rework is NOT a ledger transition; cancellation is the explicit
    /// revocation path for terminal work. This alias keeps host call
    /// sites honest about which state change happens.
    pub fn revoke_task(&mut self, id: TaskId, reason: impl Into<String>) -> AppResult<Task> {
        self.ledger.cancel(id, reason)
    }

    /// Build a resolver snapshot over exactly the task's canvases.
    /// References to canvases that are not loaded fail explicitly here,
    /// before any ledger mutation is attempted. The snapshot is owned
    /// (cloned from the host's loaded documents) so the ledger can mutate
    /// itself while resolving, without a second canvas index.
    fn resolver_for_task(&self, id: TaskId) -> AppResult<OwnedCanvasResolver> {
        let task = self.ledger.get(id)?;
        let mut resolver = OwnedCanvasResolver::new();
        let mut seen = Vec::new();
        for reference in task.document_references() {
            if seen.contains(&reference.canvas_id) {
                continue;
            }
            seen.push(reference.canvas_id);
            let document = self.engines.resolve(reference.canvas_id)?;
            if document.id != reference.canvas_id {
                return Err(wrong_canvas(reference.canvas_id, document.id));
            }
            resolver.insert(document);
        }
        Ok(resolver)
    }
}

/// Short-lived, owned resolver snapshot for one ledger transition.
struct OwnedCanvasResolver {
    documents: BTreeMap<DocumentId, Document>,
}

impl OwnedCanvasResolver {
    fn new() -> Self {
        Self {
            documents: BTreeMap::new(),
        }
    }

    fn insert(&mut self, document: Document) {
        self.documents.insert(document.id, document);
    }
}

impl CanvasResolver for OwnedCanvasResolver {
    fn resolve(&self, canvas_id: DocumentId) -> AppResult<&Document> {
        self.documents
            .get(&canvas_id)
            .ok_or_else(|| not_loaded(canvas_id))
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
