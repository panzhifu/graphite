//! Task tool operations for project binding and employee matching.

use pg_agent_core::{AgentError, AgentResult};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, ErrorCode};
use serde_json::{Value, json};

use super::super::task_matching::{self, MatchRequest};
use super::{
    TaskDepartmentArgs, TaskMatchArgs, TaskPriorityArgs, TaskProjectArgs, invalid, open_ledger,
    optional_text, parse_task_id, required_text, task_json, task_project, tool_error,
};
use crate::company_workbench::model::Priority;
use crate::company_workbench::permission_tool::CompanyPermissionContext;

pub(super) fn set_department(
    ctx: &CompanyPermissionContext,
    args: &TaskDepartmentArgs,
) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let expected = args.expected_revision;
    let department = match &args.department_id.0 {
        Some(None) => None,
        Some(Some(department_id)) if *department_id > 0 => {
            if ctx.org.department(*department_id).is_none() {
                return Err(invalid(&format!("unknown department_id: {department_id}")));
            }
            Some(
                super::super::model::DepartmentId::new(department_id.to_string())
                    .map_err(|_| invalid("invalid department_id"))?,
            )
        }
        _ => return Err(invalid("department_id must be a positive integer or null")),
    };
    let mut ledger = open_ledger(ctx)?;
    let task = ledger
        .set_department(id, expected, department)
        .map_err(tool_error)?;
    Ok(json!({"task": task_json(&task)?}))
}

pub(super) fn set_priority(
    ctx: &CompanyPermissionContext,
    args: &TaskPriorityArgs,
) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let expected = args.expected_revision;
    let priority = Priority::parse(required_text(&args.priority, "priority")?)
        .ok_or_else(|| invalid("priority must be low, normal, high or urgent"))?;
    let mut ledger = open_ledger(ctx)?;
    let task = ledger
        .set_priority(id, expected, priority)
        .map_err(tool_error)?;
    Ok(json!({"task": task_json(&task)?}))
}

pub(super) fn set_project(
    ctx: &CompanyPermissionContext,
    args: &TaskProjectArgs,
) -> AgentResult<Value> {
    let id = parse_task_id(required_text(&args.task_id, "task_id")?)?;
    let expected = args.expected_revision;
    let project_id = match &args.project_id.0 {
        Some(None) => None,
        Some(Some(value)) => Some(
            task_project::validate_active_project(&ctx.workspace.config_root, value)
                .map_err(tool_error)?,
        ),
        None => return Err(invalid("project_id must be a string or null")),
    };
    let mut ledger = open_ledger(ctx)?;
    let task = ledger
        .set_project(id, expected, project_id)
        .map_err(tool_error)?;
    Ok(json!({"task": task_json(&task)?}))
}

pub(super) fn match_employees(
    ctx: &CompanyPermissionContext,
    args: &TaskMatchArgs,
) -> AgentResult<Value> {
    let ledger = open_ledger(ctx)?;
    let task = match optional_text(args.task_id.as_deref()) {
        Some(value) => Some(ledger.get(parse_task_id(value)?).map_err(tool_error)?),
        None => None,
    };
    let explicit_text = optional_text(args.text.as_deref());
    if task.is_none() && explicit_text.is_none() {
        return Err(invalid("task_id or text is required"));
    }
    let company = DirectoryCompany::open_at(&ctx.workspace.config_root)
        .map_err(|error| directory_error("cannot open company directory", error))?;
    let organization = company
        .organization()
        .map_err(|error| directory_error("cannot read organization", error))?;
    let filter_department = match args.department_id {
        None => None,
        Some(id) if id > 0 => {
            let department = organization
                .departments
                .iter()
                .find(|department| department.id == id)
                .ok_or_else(|| invalid(&format!("unknown department {id}")))?;
            Some(department.name.clone())
        }
        Some(_) => return Err(invalid("department_id must be a positive integer")),
    };
    let preferred_department = task.as_ref().and_then(|task| {
        let id = task.department_id()?.as_str().parse::<i64>().ok()?;
        organization
            .departments
            .iter()
            .find(|department| department.id == id)
            .map(|department| department.name.clone())
    });
    if let (Some(task), Some(requested)) = (&task, filter_department.as_ref()) {
        if let Some(task_department) = preferred_department.as_ref()
            && task.department_id().is_some()
            && requested != task_department
        {
            return Err(invalid(
                "department_id filter must match the task department for task matching",
            ));
        }
        let _ = task;
    }
    let filter_department = filter_department.or_else(|| preferred_department.clone());
    let mut text = Vec::new();
    if let Some(task) = &task {
        text.push(task.title().to_owned());
        if let Some(project_id) = task.project_id() {
            match company.project(project_id) {
                Ok(project) => {
                    text.push(project.name);
                    if !project.description.trim().is_empty() {
                        text.push(project.description);
                    }
                }
                Err(_) => text.push(project_id.to_owned()),
            }
        }
    }
    if let Some(explicit) = explicit_text {
        text.push(explicit.to_owned());
    }
    let limit = match args.limit {
        None => 5,
        Some(value) => value.clamp(1, 20) as usize,
    };
    let profiles = company
        .profiles()
        .map_err(|error| directory_error("cannot read employee profiles", error))?;
    let tasks = ledger.list().map_err(tool_error)?;
    let query_text = text.join(" ");
    let candidates = task_matching::rank_candidates(
        &profiles,
        &tasks,
        &MatchRequest {
            text: &query_text,
            department: filter_department.as_deref(),
            preferred_department: preferred_department.as_deref(),
            limit,
        },
    );
    Ok(json!({"candidates": candidates}))
}

fn directory_error(context: &str, error: String) -> AgentError {
    tool_error(AppError::new(
        ErrorCode::CommandRejected,
        format!("{context}: {error}"),
    ))
}
