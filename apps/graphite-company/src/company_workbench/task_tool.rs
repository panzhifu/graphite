//! Native company task tools backed by the SQLite task ledger and the
//! persistent company document canvas for pins and diff proof.

use graphite_company_model::CanvasRef;
use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_error::{AppError, ErrorCode};
use pg_github::{GhCli, GitHubClient};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::canvas_task_repository::CanvasTaskRepository;
use super::document_adapter::EngineCanvasResolver;
use super::ledger::TaskLedger;
use super::model::{
    DepartmentId, EmployeeId, ReviewAuthorization, ReviewOutcome, ReviewerKind, TaskId, TaskStatus,
};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::{LEVEL_BOSS, capabilities};
use super::task::Task;
use super::workspace_store::parse_document_id;
use super::{github_flow, task_project};

#[path = "task_tool_extra.rs"]
mod extra;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskOp {
    Query,
    Create,
    Assign,
    Project,
    Department,
    Match,
    Update,
    Review,
    Cancel,
}

impl TaskOp {
    pub const ALL: [Self; 9] = [
        Self::Query,
        Self::Create,
        Self::Assign,
        Self::Project,
        Self::Department,
        Self::Match,
        Self::Update,
        Self::Review,
        Self::Cancel,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.task.query",
            Self::Create => "company.task.create",
            Self::Assign => "company.task.assign",
            Self::Project => "company.task.set_project",
            Self::Department => "company.task.set_department",
            Self::Match => "company.task.match",
            Self::Update => "company.task.update",
            Self::Review => "company.task.review",
            Self::Cancel => "company.task.cancel",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query | Self::Match => capabilities::TASK_READ,
            Self::Create => capabilities::TASK_CREATE,
            Self::Assign | Self::Project | Self::Department => capabilities::TASK_ASSIGN,
            Self::Update => capabilities::TASK_UPDATE_OWN,
            Self::Review => capabilities::TASK_REVIEW,
            Self::Cancel => capabilities::TASK_CANCEL,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query | Self::Match => ToolRisk::ReadOnly,
            _ => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "List company tasks (optional status/project/assignee filters) or get one task with baseline/candidate document pins, diffs and review history."
            }
            Self::Create => {
                "Create a company task. Optionally link company documents by document_id, assign an employee, link a project node and mark it Ready."
            }
            Self::Assign => {
                "Reassign a company task using its current revision. Pass assignee_id=null to unassign."
            }
            Self::Project => {
                "Set or clear a company task's project node using its current revision (only before the task starts). Pass project_id=null to unlink."
            }
            Self::Department => {
                "Set or clear a company task's department using its current revision (only before the task starts). Pass department_id=null to clear."
            }
            Self::Match => {
                "Suggest active employees for a task by matching skills, direction, tags and department, with open task load as a tie-breaker."
            }
            Self::Update => {
                "Advance an owned task: start (pins documents), propose_completion (requires changed documents), block or resume."
            }
            Self::Review => {
                "Submit a review decision (accepted / rejected / changes_requested) for a task awaiting document review."
            }
            Self::Cancel => "Cancel a non-terminal company task with a reason.",
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "get"]},
                    "task_id": {"type": "string", "description": "Task UUID for action=get."},
                    "status": {"type": "string", "description": "Optional status filter for action=list."},
                    "project_id": {"type": "string", "description": "Optional project node filter for action=list."},
                    "assignee_id": {"type": "string", "description": "Optional employee id filter for action=list."},
                    "department_id": {"type": "integer", "minimum": 1, "description": "Optional department id filter for action=list."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Create => json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "department_id": {"type": "integer", "minimum": 1},
                    "assignee_id": {"type": ["string", "null"], "description": "Employee id such as GH-0002."},
                    "documents": {
                        "type": "array",
                        "items": {"type": ["string", "object"]},
                        "description": "Company document ids, or {canvas_id, node_id} references."
                    },
                    "project_id": {"type": "string", "description": "Optional company project node PRJ-xxxx for project worktree check/merge tasks."},
                    "ready": {"type": "boolean", "description": "Mark Ready immediately; requires at least one document or a project."}
                },
                "required": ["title"],
                "additionalProperties": false
            }),
            Self::Assign => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "assignee_id": {"type": ["string", "null"]}
                },
                "required": ["task_id", "expected_revision", "assignee_id"],
                "additionalProperties": false
            }),
            Self::Project => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "project_id": {"type": ["string", "null"], "description": "Active project node PRJ-xxxx or null to unlink."}
                },
                "required": ["task_id", "expected_revision", "project_id"],
                "additionalProperties": false
            }),
            Self::Department => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "department_id": {"type": ["integer", "null"], "description": "Department id or null to clear."}
                },
                "required": ["task_id", "expected_revision", "department_id"],
                "additionalProperties": false
            }),
            Self::Match => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string", "description": "Existing task whose title/department/project inform the match."},
                    "text": {"type": "string", "description": "Optional extra task requirement text."},
                    "department_id": {"type": "integer", "minimum": 1, "description": "Optional exact department filter."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20}
                },
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "action": {"type": "string", "enum": ["start", "propose_completion", "block", "resume"]},
                    "reason": {"type": "string", "description": "Required for action=block."}
                },
                "required": ["task_id", "action"],
                "additionalProperties": false
            }),
            Self::Review => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "outcome": {"type": "string", "enum": ["accepted", "rejected", "changes_requested"]},
                    "comment": {"type": "string"}
                },
                "required": ["task_id", "outcome"],
                "additionalProperties": false
            }),
            Self::Cancel => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "reason": {"type": "string"}
                },
                "required": ["task_id", "reason"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct TaskTool {
    op: TaskOp,
}

impl TaskTool {
    pub fn all() -> Vec<Self> {
        TaskOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: TaskOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for TaskTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        execute(ctx, self.op, arguments)
    }
}

fn execute(
    ctx: &mut CompanyPermissionContext,
    op: TaskOp,
    arguments: &Value,
) -> AgentResult<String> {
    let object = arguments
        .as_object()
        .ok_or_else(|| invalid("arguments must be an object"))?;
    let value = match op {
        TaskOp::Query => query(ctx, object)?,
        TaskOp::Create => create(ctx, object)?,
        TaskOp::Assign => assign(ctx, object)?,
        TaskOp::Project => extra::set_project(ctx, object)?,
        TaskOp::Department => extra::set_department(ctx, object)?,
        TaskOp::Match => extra::match_employees(ctx, object)?,
        TaskOp::Update => update(ctx, object)?,
        TaskOp::Review => review(ctx, object)?,
        TaskOp::Cancel => cancel(ctx, object)?,
    };
    serde_json::to_string(&value).map_err(|error| invalid(&format!("serialize result: {error}")))
}

fn query(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(
        object,
        &[
            "action",
            "task_id",
            "status",
            "project_id",
            "assignee_id",
            "department_id",
        ],
    )?;
    let ledger = open_ledger(ctx)?;
    match required_str(object, "action")? {
        "list" => {
            let status_filter = optional_string(object, "status");
            if let Some(filter) = status_filter {
                parse_status(filter)?;
            }
            let project_filter = optional_string(object, "project_id");
            let assignee_filter = optional_string(object, "assignee_id");
            let department_filter = optional_string(object, "department_id");
            let tasks = ledger.list().map_err(tool_error)?;
            let tasks: Vec<_> = tasks
                .into_iter()
                .filter(|task| {
                    status_filter
                        .is_none_or(|filter| task.status().to_string().eq_ignore_ascii_case(filter))
                        && project_filter.is_none_or(|filter| task.project_id() == Some(filter))
                        && assignee_filter.is_none_or(|filter| {
                            task.assignee_id().is_some_and(|id| id.as_str() == filter)
                        })
                        && department_filter.is_none_or(|filter| {
                            task.department_id().is_some_and(|id| id.as_str() == filter)
                        })
                })
                .map(|task| {
                    json!({
                        "task_id": task.id().to_string(),
                        "title": task.title(),
                        "status": task.status().to_string(),
                        "department_id": task.department_id().map(ToString::to_string),
                        "assignee_id": task.assignee_id().map(ToString::to_string),
                        "project_id": task.project_id(),
                        "revision": task.revision(),
                        "document_references": task.document_references(),
                        "pull_request": task.pull_request(),
                        "blocked_reason": task.blocked_reason()
                    })
                })
                .collect();
            Ok(json!({"tasks": tasks}))
        }
        "get" => {
            require_keys(object, &["task_id"])?;
            let id = parse_task_id(required_str(object, "task_id")?)?;
            let task = ledger.get(id).map_err(tool_error)?;
            Ok(json!({"task": task_json(&task)?}))
        }
        _ => Err(invalid("unsupported action")),
    }
}

fn create(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(
        object,
        &[
            "title",
            "department_id",
            "assignee_id",
            "documents",
            "ready",
            "project_id",
        ],
    )?;
    require_keys(object, &["title"])?;
    let title = required_str(object, "title")?;
    let department = match object.get("department_id") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_i64()
                .filter(|id| *id > 0)
                .ok_or_else(|| invalid("department_id must be a positive integer"))?,
        ),
    };
    if let Some(department) = department
        && ctx.org.department(department).is_none()
    {
        return Err(invalid(&format!("unknown department {department}")));
    }
    let assignee = nullable_employee(object, "assignee_id")?;
    if let Some(assignee) = &assignee
        && ctx.org.member(assignee.as_str()).is_none()
    {
        return Err(invalid(&format!("unknown employee {assignee}")));
    }
    let references = parse_documents(ctx, object.get("documents"))?;
    let ready = match object.get("ready") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(invalid("ready must be a boolean")),
    };
    let department = department
        .map(|id| DepartmentId::new(id.to_string()).map_err(|_| invalid("invalid department_id")))
        .transpose()?;
    let project_id = object
        .get("project_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let project_id = project_id
        .map(|project_id| {
            task_project::validate_active_project(&ctx.workspace.config_root, &project_id)
                .map_err(tool_error)
        })
        .transpose()?;
    if ready && references.is_empty() && project_id.is_none() {
        return Err(invalid(
            "ready task requires at least one document reference or a project",
        ));
    }
    validate_task_assignee(ctx, department.as_ref(), assignee.as_ref())?;
    let task = Task::new(title, department, assignee, references)
        .map_err(tool_error)?
        .with_project(project_id);
    let mut ledger = open_ledger(ctx)?;
    let created = ledger.create(task).map_err(tool_error)?;
    let task = if ready {
        ledger.mark_ready(created.id()).map_err(tool_error)?
    } else {
        created
    };
    Ok(json!({"task": task_json(&task)?}))
}

fn assign(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["task_id", "expected_revision", "assignee_id"])?;
    require_keys(object, &["task_id", "expected_revision", "assignee_id"])?;
    let id = parse_task_id(required_str(object, "task_id")?)?;
    let expected = object
        .get("expected_revision")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("expected_revision must be a non-negative integer"))?;
    let assignee = nullable_employee(object, "assignee_id")?;
    if let Some(assignee) = &assignee
        && ctx.org.member(assignee.as_str()).is_none()
    {
        return Err(invalid(&format!("unknown employee {assignee}")));
    }
    let mut ledger = open_ledger(ctx)?;
    let current = ledger.get(id).map_err(tool_error)?;
    validate_task_assignee(ctx, current.department_id(), assignee.as_ref())?;
    let task = ledger
        .reassign(id, expected, assignee)
        .map_err(tool_error)?;
    Ok(json!({"task": task_json(&task)?}))
}

fn update(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["task_id", "action", "reason"])?;
    require_keys(object, &["task_id", "action"])?;
    let id = parse_task_id(required_str(object, "task_id")?)?;
    let action = required_str(object, "action")?;
    let mut ledger = open_ledger(ctx)?;
    let task = ledger.get(id).map_err(tool_error)?;
    if !may_act_on_task(ctx, &task)? {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "only the assignee or a task manager may update this task",
        )));
    }
    let task = match action {
        "start" => {
            if task.project_id().is_some() {
                task_project::ensure_worktree(&ctx.workspace.config_root, &task)
                    .map_err(tool_error)?;
            }
            let docs = open_documents(ctx)?;
            let resolver = EngineCanvasResolver::new(docs.engine.document());
            ledger.start(id, &resolver).map_err(tool_error)?
        }
        "propose_completion" => {
            if !has_capability(ctx, capabilities::TASK_PROPOSE_OWN)? {
                return Err(tool_error(AppError::new(
                    ErrorCode::PermissionDenied,
                    "missing capability company.task.propose_own",
                )));
            }
            let docs = open_documents(ctx)?;
            let resolver = EngineCanvasResolver::new(docs.engine.document());
            ledger
                .propose_completion(id, &resolver)
                .map_err(tool_error)?
        }
        "block" => {
            require_keys(object, &["reason"])?;
            ledger
                .block(id, required_str(object, "reason")?)
                .map_err(tool_error)?
        }
        "resume" => ledger.resume(id).map_err(tool_error)?,
        _ => return Err(invalid("unsupported action")),
    };
    Ok(json!({"task": task_json(&task)?}))
}

fn review(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["task_id", "outcome", "comment"])?;
    require_keys(object, &["task_id", "outcome"])?;
    let id = parse_task_id(required_str(object, "task_id")?)?;
    let outcome = match required_str(object, "outcome")? {
        "accepted" => ReviewOutcome::Accepted,
        "rejected" => ReviewOutcome::Rejected,
        "changes_requested" => ReviewOutcome::ChangesRequested,
        _ => return Err(invalid("unsupported review outcome")),
    };
    let comment = object
        .get("comment")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|comment| !comment.is_empty())
        .map(str::to_owned);
    let ledger = open_ledger(ctx)?;
    let task = ledger.get(id).map_err(tool_error)?;
    let authorization = review_authorization(ctx, &task)?;
    let docs = open_documents(ctx)?;
    let resolver = EngineCanvasResolver::new(docs.engine.document());
    let client = GitHubClient::new(GhCli::new());
    let reviewed = github_flow::review_task_with(
        &ctx.workspace.config_root,
        &client,
        id,
        &authorization,
        outcome,
        comment,
        &resolver,
    )
    .map_err(tool_error)?;
    Ok(json!({"task": task_json(&reviewed)?}))
}

fn cancel(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["task_id", "reason"])?;
    require_keys(object, &["task_id", "reason"])?;
    let id = parse_task_id(required_str(object, "task_id")?)?;
    let reason = required_str(object, "reason")?;
    let client = GitHubClient::new(GhCli::new());
    let task = github_flow::cancel_task_with(&ctx.workspace.config_root, &client, id, reason)
        .map_err(tool_error)?;
    Ok(json!({"task": task_json(&task)?}))
}

fn open_ledger(ctx: &CompanyPermissionContext) -> AgentResult<TaskLedger<CanvasTaskRepository>> {
    let repository = CanvasTaskRepository::open_in_workspace(&ctx.workspace).map_err(tool_error)?;
    Ok(TaskLedger::new(repository))
}

fn open_documents(
    ctx: &CompanyPermissionContext,
) -> AgentResult<super::workspace_store::CompanyDocuments> {
    ctx.workspace.open_documents().map_err(tool_error)
}

fn parse_documents(
    ctx: &CompanyPermissionContext,
    value: Option<&Value>,
) -> AgentResult<Vec<CanvasRef>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .ok_or_else(|| invalid("documents must be an array"))?;
    let mut references = Vec::new();
    let mut company_docs = None;
    for item in items {
        match item {
            Value::String(id) => {
                let id = parse_document_id(id).map_err(tool_error)?;
                if company_docs.is_none() {
                    company_docs = Some(open_documents(ctx)?);
                }
                let reference = company_docs
                    .as_ref()
                    .expect("loaded above")
                    .reference(id)
                    .map_err(tool_error)?;
                references.push(reference);
            }
            Value::Object(_) => {
                let reference: CanvasRef = serde_json::from_value(item.clone())
                    .map_err(|error| invalid(&format!("invalid document reference: {error}")))?;
                references.push(reference);
            }
            _ => return Err(invalid("documents entries must be ids or references")),
        }
    }
    Ok(references)
}

fn nullable_employee(object: &Map<String, Value>, key: &str) -> AgentResult<Option<EmployeeId>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => EmployeeId::new(value.trim())
            .map(Some)
            .map_err(|_| invalid("invalid employee id")),
        Some(_) => Err(invalid(&format!("{key} must be an employee id or null"))),
    }
}

fn parse_task_id(value: &str) -> AgentResult<TaskId> {
    TaskId::parse(value.trim()).map_err(|_| invalid("invalid task_id"))
}

fn parse_status(value: &str) -> AgentResult<TaskStatus> {
    match value.trim().to_ascii_lowercase().as_str() {
        "proposed" => Ok(TaskStatus::Proposed),
        "ready" => Ok(TaskStatus::Ready),
        "inprogress" | "in_progress" => Ok(TaskStatus::InProgress),
        "awaitingdocumentreview" | "awaiting_document_review" => {
            Ok(TaskStatus::AwaitingDocumentReview)
        }
        "completed" => Ok(TaskStatus::Completed),
        "blocked" => Ok(TaskStatus::Blocked),
        "cancelled" => Ok(TaskStatus::Cancelled),
        other => Err(invalid(&format!("unknown task status `{other}`"))),
    }
}

fn has_capability(ctx: &CompanyPermissionContext, capability: &str) -> AgentResult<bool> {
    ctx.permissions
        .effective_capabilities(&ctx.actor)
        .map(|caps| caps.contains(capability))
        .map_err(tool_error)
}

fn may_act_on_task(ctx: &CompanyPermissionContext, task: &Task) -> AgentResult<bool> {
    if task
        .assignee_id()
        .is_some_and(|id| id.as_str() == ctx.actor)
    {
        return Ok(true);
    }
    let caps = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(tool_error)?;
    Ok(ctx.actor == "operator"
        || caps.contains(capabilities::TASK_ASSIGN)
        || caps.contains(capabilities::PERMISSION_GRANT))
}

fn review_authorization(
    ctx: &CompanyPermissionContext,
    task: &Task,
) -> AgentResult<ReviewAuthorization> {
    let reviewer = EmployeeId::new(&ctx.actor).map_err(|_| invalid("invalid actor employee id"))?;
    let caps = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(tool_error)?;
    let level = ctx
        .permissions
        .employee_level(&ctx.actor)
        .map_err(tool_error)?
        .unwrap_or(1);
    if ctx.actor == "operator"
        || level >= LEVEL_BOSS
        || caps.contains(capabilities::PERMISSION_GRANT)
    {
        return Ok(ReviewAuthorization::mint(
            reviewer,
            ReviewerKind::Boss,
            None,
        ));
    }
    let Some(department) = task.department_id() else {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "task has no department; only a boss may review it",
        )));
    };
    let department_id: i64 = department
        .as_str()
        .parse()
        .map_err(|_| invalid("task department id is invalid"))?;
    if ctx
        .org
        .supervises_department(&ctx.permissions, &ctx.actor, department_id)
        .map_err(tool_error)?
    {
        return Ok(ReviewAuthorization::mint(
            reviewer,
            ReviewerKind::DepartmentSupervisor,
            Some(department.clone()),
        ));
    }
    Err(tool_error(AppError::new(
        ErrorCode::PermissionDenied,
        "only the boss or the department supervisor may review this task",
    )))
}

fn validate_task_assignee(
    ctx: &CompanyPermissionContext,
    department: Option<&DepartmentId>,
    assignee: Option<&EmployeeId>,
) -> AgentResult<()> {
    let Some(assignee) = assignee else {
        return Ok(());
    };
    let Some(department) = department else {
        return Err(invalid(
            "task must have a department before assigning an employee",
        ));
    };
    let department_id: i64 = department
        .as_str()
        .parse()
        .map_err(|_| invalid("task department id is invalid"))?;
    let member = ctx
        .org
        .member(assignee.as_str())
        .ok_or_else(|| invalid(&format!("unknown employee {assignee}")))?;
    if member.department_id != Some(department_id) {
        return Err(invalid(
            "cross-department assignment is not allowed; assignee must belong to the task department",
        ));
    }
    Ok(())
}

fn task_json(task: &Task) -> AgentResult<Value> {
    serde_json::to_value(task).map_err(|error| invalid(&format!("serialize task: {error}")))
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("unexpected argument field"));
    }
    Ok(())
}

fn require_keys(object: &Map<String, Value>, keys: &[&str]) -> AgentResult<()> {
    for key in keys {
        if !object.contains_key(*key) {
            return Err(invalid(&format!("missing required field `{key}`")));
        }
    }
    Ok(())
}

fn optional_string<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.task: {message}"))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "company.task".into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
#[path = "task_tool_tests.rs"]
mod tests;
