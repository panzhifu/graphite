//! Native company task tools backed by the SQLite task ledger and the
//! persistent company document canvas for pins and diff proof.

use graphite_company_model::CanvasRef;
use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_error::{AppError, ErrorCode};
use pg_github::{GhCli, GitHubClient};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, NullableField, Tool, ToolCall, schema_for_type};
use serde_json::{Value, json};

use super::canvas_task_repository::CanvasTaskRepository;
use super::document_adapter::EngineCanvasResolver;
use super::ledger::TaskLedger;
use super::model::{
    DepartmentId, EmployeeId, Priority, ReviewAuthorization, ReviewOutcome, ReviewerKind, TaskId,
    TaskStatus,
};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::{LEVEL_BOSS, capabilities};
use super::task::Task;
use super::workspace_store::parse_document_id;
use super::{github_flow, task_project};

#[path = "task_tool_extra.rs"]
mod extra;

#[path = "task_tool_spec.rs"]
mod spec;
use spec::TaskOp;

#[path = "task_tool_args.rs"]
mod task_tool_args;
use task_tool_args::*;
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
    type Args = TaskArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        match self.op {
            TaskOp::Query => schema_for_type::<TaskQueryArgs>(),
            TaskOp::Create => schema_for_type::<TaskCreateArgs>(),
            TaskOp::Assign => schema_for_type::<TaskAssignArgs>(),
            TaskOp::Project => schema_for_type::<TaskProjectArgs>(),
            TaskOp::Department => schema_for_type::<TaskDepartmentArgs>(),
            TaskOp::Priority => schema_for_type::<TaskPriorityArgs>(),
            TaskOp::Match => schema_for_type::<TaskMatchArgs>(),
            TaskOp::Update => schema_for_type::<TaskUpdateArgs>(),
            TaskOp::Review => schema_for_type::<TaskReviewArgs>(),
            TaskOp::Cancel => schema_for_type::<TaskCancelArgs>(),
        }
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<TaskArgs> {
        match self.op {
            TaskOp::Query => serde_json::from_value::<TaskQueryArgs>(arguments)
                .map(TaskArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Create => serde_json::from_value::<TaskCreateArgs>(arguments)
                .map(TaskArgs::Create)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Assign => serde_json::from_value::<TaskAssignArgs>(arguments)
                .map(TaskArgs::Assign)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Project => serde_json::from_value::<TaskProjectArgs>(arguments)
                .map(TaskArgs::Project)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Department => serde_json::from_value::<TaskDepartmentArgs>(arguments)
                .map(TaskArgs::Department)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Priority => serde_json::from_value::<TaskPriorityArgs>(arguments)
                .map(TaskArgs::Priority)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Match => serde_json::from_value::<TaskMatchArgs>(arguments)
                .map(TaskArgs::Match)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Update => serde_json::from_value::<TaskUpdateArgs>(arguments)
                .map(TaskArgs::Update)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Review => serde_json::from_value::<TaskReviewArgs>(arguments)
                .map(TaskArgs::Review)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            TaskOp::Cancel => serde_json::from_value::<TaskCancelArgs>(arguments)
                .map(TaskArgs::Cancel)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: TaskArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match (self.op, args) {
            (TaskOp::Query, TaskArgs::Query(args)) => query(ctx, &args)?,
            (TaskOp::Create, TaskArgs::Create(args)) => create(ctx, &args)?,
            (TaskOp::Assign, TaskArgs::Assign(args)) => assign(ctx, &args)?,
            (TaskOp::Project, TaskArgs::Project(args)) => extra::set_project(ctx, &args)?,
            (TaskOp::Department, TaskArgs::Department(args)) => extra::set_department(ctx, &args)?,
            (TaskOp::Priority, TaskArgs::Priority(args)) => extra::set_priority(ctx, &args)?,
            (TaskOp::Match, TaskArgs::Match(args)) => extra::match_employees(ctx, &args)?,
            (TaskOp::Update, TaskArgs::Update(args)) => update(ctx, &args)?,
            (TaskOp::Review, TaskArgs::Review(args)) => review(ctx, &args)?,
            (TaskOp::Cancel, TaskArgs::Cancel(args)) => cancel(ctx, &args)?,
            _ => return Err(invalid("arguments do not match task operation")),
        };
        Ok(ToolOutput::json(value))
    }
}

fn query(ctx: &CompanyPermissionContext, args: &TaskQueryArgs) -> AgentResult<Value> {
    let ledger = open_ledger(ctx)?;
    match required_text(&args.action, "action")? {
        "list" => {
            let status_filter = optional_text(args.status.as_deref());
            if let Some(filter) = status_filter {
                parse_status(filter)?;
            }
            let priority_filter = optional_text(args.priority.as_deref())
                .map(|value| {
                    Priority::parse(value)
                        .ok_or_else(|| invalid("priority must be low, normal, high or urgent"))
                })
                .transpose()?;
            let project_filter = optional_text(args.project_id.as_deref());
            let assignee_filter = optional_text(args.assignee_id.as_deref());
            let department_text = args.department_id.map(|id| id.to_string());
            let department_filter = optional_text(department_text.as_deref());
            let tasks = ledger.list().map_err(tool_error)?;
            let tasks: Vec<_> = tasks
                .into_iter()
                .filter(|task| {
                    status_filter
                        .is_none_or(|filter| task.status().to_string().eq_ignore_ascii_case(filter))
                        && priority_filter.is_none_or(|filter| task.priority() == filter)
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
                        "priority": task.priority().as_str(),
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
            let id = parse_task_id(required_option_text(args.task_id.as_deref(), "task_id")?)?;
            let task = ledger.get(id).map_err(tool_error)?;
            Ok(json!({"task": task_json(&task)?}))
        }
        _ => Err(invalid("unsupported action")),
    }
}

fn create(ctx: &CompanyPermissionContext, args: &TaskCreateArgs) -> AgentResult<Value> {
    let title = required_text(&args.title, "title")?;
    let department = match args.department_id {
        None => None,
        Some(id) if id > 0 => Some(id),
        Some(_) => return Err(invalid("department_id must be a positive integer")),
    };
    if let Some(department) = department
        && ctx.org.department(department).is_none()
    {
        return Err(invalid(&format!("unknown department {department}")));
    }
    let assignee = nullable_employee(&args.assignee_id, "assignee_id")?;
    if let Some(assignee) = &assignee
        && ctx.org.member(assignee.as_str()).is_none()
    {
        return Err(invalid(&format!("unknown employee {assignee}")));
    }
    let references = parse_documents(ctx, args.documents.as_deref())?;
    let ready = args.ready.unwrap_or(false);
    let department = department
        .map(|id| DepartmentId::new(id.to_string()).map_err(|_| invalid("invalid department_id")))
        .transpose()?;
    let project_id = args
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let project_id = project_id
        .map(|project_id| {
            task_project::validate_active_project(&ctx.workspace.config_root, &project_id)
                .map_err(tool_error)
        })
        .transpose()?;
    let priority = optional_text(args.priority.as_deref())
        .map(|value| {
            Priority::parse(value)
                .ok_or_else(|| invalid("priority must be low, normal, high or urgent"))
        })
        .transpose()?
        .unwrap_or_default();
    if ready && references.is_empty() && project_id.is_none() {
        return Err(invalid(
            "ready task requires at least one document reference or a project",
        ));
    }
    validate_task_assignee(ctx, department.as_ref(), assignee.as_ref())?;
    let task = Task::new(title, department, assignee, references)
        .map_err(tool_error)?
        .with_project(project_id)
        .with_priority(priority);
    let mut ledger = open_ledger(ctx)?;
    let created = ledger.create(task).map_err(tool_error)?;
    let task = if ready {
        ledger.mark_ready(created.id()).map_err(tool_error)?
    } else {
        created
    };
    Ok(json!({"task": task_json(&task)?}))
}

fn assign(ctx: &CompanyPermissionContext, args: &TaskAssignArgs) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let expected = args.expected_revision;
    let assignee = nullable_employee(&args.assignee_id, "assignee_id")?;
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

fn update(ctx: &CompanyPermissionContext, args: &TaskUpdateArgs) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let action = required_text(&args.action, "action")?;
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
        "block" => ledger
            .block(id, required_option_text(args.reason.as_deref(), "reason")?)
            .map_err(tool_error)?,
        "resume" => ledger.resume(id).map_err(tool_error)?,
        _ => return Err(invalid("unsupported action")),
    };
    Ok(json!({"task": task_json(&task)?}))
}

fn review(ctx: &CompanyPermissionContext, args: &TaskReviewArgs) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let outcome = match required_text(&args.outcome, "outcome")? {
        "accepted" => ReviewOutcome::Accepted,
        "rejected" => ReviewOutcome::Rejected,
        "changes_requested" => ReviewOutcome::ChangesRequested,
        _ => return Err(invalid("unsupported review outcome")),
    };
    let comment = args
        .comment
        .as_deref()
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

fn cancel(ctx: &CompanyPermissionContext, args: &TaskCancelArgs) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let reason = required_text(&args.reason, "reason")?;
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
    items: Option<&[Value]>,
) -> AgentResult<Vec<CanvasRef>> {
    let Some(items) = items else {
        return Ok(Vec::new());
    };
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

fn nullable_employee(field: &NullableField<String>, key: &str) -> AgentResult<Option<EmployeeId>> {
    match &field.0 {
        None | Some(None) => Ok(None),
        Some(Some(value)) if !value.trim().is_empty() => EmployeeId::new(value.trim())
            .map(Some)
            .map_err(|_| invalid("invalid employee id")),
        Some(Some(_)) => Err(invalid(&format!("{key} must be an employee id or null"))),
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

fn required_text<'a>(value: &'a str, key: &str) -> AgentResult<&'a str> {
    let value = value.trim();
    if value.is_empty() {
        Err(invalid(&format!("{key} must be a non-empty string")))
    } else {
        Ok(value)
    }
}

fn required_option_text<'a>(value: Option<&'a str>, key: &str) -> AgentResult<&'a str> {
    match value {
        Some(value) => required_text(value, key),
        None => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn optional_text(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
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
