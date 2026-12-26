//! Execution handlers for employee memory tools.

use graphite_company_model::{EmployeeMemory, MemoryStatus};
use pg_agent_core::{
    AgentError, AgentResult, KnowledgeAction, KnowledgeKind, KnowledgeOutcome, KnowledgeQuery,
    SessionId,
};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, ErrorCode};
use serde_json::{Map, Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::super::permission_tool::CompanyPermissionContext;
use super::super::permissions::{DEFAULT_LEVEL, LEVEL_BOSS, capabilities};

pub(super) fn query(
    ctx: &CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(
        object,
        &[
            "action",
            "employee_id",
            "query",
            "project",
            "module",
            "status",
            "memory_id",
        ],
    )?;
    let company = open_company(ctx)?;
    let action = required_str(object, "action")?;
    match action {
        "search" => {
            let employee_id = target_employee(ctx, object)?;
            authorize_read(ctx, &employee_id)?;
            let status = optional_str(object, "status")?.unwrap_or("verified");
            if !matches!(status, "verified" | "pending" | "disabled" | "all") {
                return Err(invalid("status must be verified, pending, disabled or all"));
            }
            let query_text = optional_plain_string(object, "query")?.unwrap_or_default();
            let project = optional_plain_string(object, "project")?;
            let module = optional_plain_string(object, "module")?;
            let snapshot = company
                .directory()
                .snapshot()
                .map_err(|error| tool_error(error.to_string()))?;
            let node = snapshot
                .employee(&parse_employee(&employee_id)?)
                .ok_or_else(|| tool_error(format!("unknown employee {employee_id}")))?;
            let archived: std::collections::HashSet<&str> = snapshot
                .meta
                .archived_projects
                .iter()
                .map(|project| project.project.as_str())
                .collect();
            let memory_of = |id: i64| node.memories.iter().find(|memory| memory.id == id);
            let database = ctx.workspace.database_path().map_err(tool_error)?;
            let detail = format!(
                "status={status} query={}",
                query_text.chars().take(128).collect::<String>()
            );
            let recorded = Arc::new(AtomicBool::new(false));
            let mut rows = Vec::new();
            if matches!(status, "verified" | "all") {
                let observer_recorded = recorded.clone();
                let observer_db = database.clone();
                let observer_actor = ctx.actor.clone();
                let observer_target = employee_id.clone();
                let observer_detail = detail.clone();
                let knowledge = super::super::knowledge::knowledge_for_employee(
                    &ctx.workspace.config_root,
                    &employee_id,
                )
                .with_observer(move |audit| {
                    if audit.action == KnowledgeAction::Read
                        && audit.outcome == KnowledgeOutcome::Allowed
                        && audit.key.is_none()
                        && !observer_recorded.swap(true, Ordering::SeqCst)
                        && let Err(error) = pg_employee::memory_audit::record_memory_audit(
                            &observer_db,
                            &observer_actor,
                            &observer_target,
                            "memory.query",
                            Some(capabilities::MEMORY_READ),
                            Some(&observer_detail),
                        )
                    {
                        log::warn!(target: "company.memory", "memory query audit failed: {error}");
                    }
                });
                let mut query =
                    KnowledgeQuery::text(query_text.clone()).with_kind(KnowledgeKind::Memory);
                if query_text.trim().is_empty() {
                    query = query.include_unmatched();
                }
                let hits = knowledge
                    .search(&SessionId::new("company.memory.query"), &query)
                    .map_err(tool_error)?;
                for hit in hits {
                    let Some(id) = memory_id_from_key(&hit.item.key.id) else {
                        continue;
                    };
                    let Some(memory) = memory_of(id) else {
                        continue;
                    };
                    if memory.status != MemoryStatus::Verified
                        || memory.superseded_at.is_some()
                        || archived.contains(memory.project.as_str())
                    {
                        continue;
                    }
                    if !matches_filters(memory, project.as_deref(), module.as_deref()) {
                        continue;
                    }
                    let mut row = memory_json(&employee_id, memory);
                    row["score"] = json!(hit.score);
                    rows.push(row);
                }
            }
            if matches!(status, "pending" | "all") {
                let needle = query_text.to_lowercase();
                let mut pending: Vec<_> = node
                    .memories
                    .iter()
                    .filter(|memory| {
                        memory.status == MemoryStatus::Pending
                            && memory.superseded_at.is_none()
                            && !archived.contains(memory.project.as_str())
                            && matches_filters(memory, project.as_deref(), module.as_deref())
                            && (needle.is_empty() || memory_matches(memory, &needle))
                    })
                    .collect();
                pending.sort_by(|left, right| {
                    right
                        .created_at
                        .cmp(&left.created_at)
                        .then_with(|| right.id.cmp(&left.id))
                });
                for memory in pending {
                    rows.push(memory_json(&employee_id, memory));
                }
            }
            if matches!(status, "disabled" | "all") {
                let needle = query_text.to_lowercase();
                let mut disabled: Vec<_> = node
                    .memories
                    .iter()
                    .filter(|memory| {
                        memory.status == MemoryStatus::Disabled
                            && !archived.contains(memory.project.as_str())
                            && matches_filters(memory, project.as_deref(), module.as_deref())
                            && (needle.is_empty() || memory_matches(memory, &needle))
                    })
                    .collect();
                disabled.sort_by(|left, right| {
                    right
                        .created_at
                        .cmp(&left.created_at)
                        .then_with(|| right.id.cmp(&left.id))
                });
                for memory in disabled {
                    rows.push(memory_json(&employee_id, memory));
                }
            }
            if !recorded.load(Ordering::SeqCst) {
                pg_employee::memory_audit::record_memory_audit(
                    &database,
                    &ctx.actor,
                    &employee_id,
                    "memory.query",
                    Some(capabilities::MEMORY_READ),
                    Some(&detail),
                )
                .map_err(tool_error)?;
            }
            Ok(json!({
                "employee_id": employee_id,
                "status": status,
                "count": rows.len(),
                "memories": rows,
            }))
        }
        "get" => {
            let employee_id = target_employee(ctx, object)?;
            authorize_read(ctx, &employee_id)?;
            require_keys(object, &["memory_id"])?;
            let memory_id = required_i64(object, "memory_id")?;
            let snapshot = company
                .directory()
                .snapshot()
                .map_err(|error| tool_error(error.to_string()))?;
            let node = snapshot
                .employee(&parse_employee(&employee_id)?)
                .ok_or_else(|| tool_error(format!("unknown employee {employee_id}")))?;
            let memory = node
                .memories
                .iter()
                .find(|memory| memory.id == memory_id)
                .ok_or_else(|| invalid("memory not found for employee"))?;
            let archived = snapshot
                .meta
                .archived_projects
                .iter()
                .any(|project| project.project == memory.project);
            let mut value = memory_json(&employee_id, memory);
            value["archived"] = json!(archived);
            let database = ctx.workspace.database_path().map_err(tool_error)?;
            pg_employee::memory_audit::record_memory_audit(
                &database,
                &ctx.actor,
                &employee_id,
                "memory.query",
                Some(capabilities::MEMORY_READ),
                Some(&format!("action=get memory_id={memory_id}")),
            )
            .map_err(tool_error)?;
            Ok(json!({"employee_id": employee_id, "memory": value}))
        }
        other => Err(invalid(&format!("unknown action {other}"))),
    }
}

pub(super) fn propose(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(
        object,
        &["employee_id", "project", "module", "summary", "evidence"],
    )?;
    require_keys(object, &["project", "module", "summary", "evidence"])?;
    let employee_id = target_employee(ctx, object)?;
    authorize_write_for(ctx, &employee_id)?;
    let project = required_str(object, "project")?.to_owned();
    let module = required_str(object, "module")?.to_owned();
    let summary = required_str(object, "summary")?.to_owned();
    let evidence = required_str(object, "evidence")?.to_owned();
    let company = open_company(ctx)?;
    let id = company
        .remember(&employee_id, &project, &module, &summary, &evidence)
        .map_err(tool_error)?;
    audit(
        ctx,
        &employee_id,
        "memory.propose",
        Some(capabilities::MEMORY_PROPOSE),
        Some(&format!("memory_id={id} project={project} module={module}")),
    )?;
    Ok(json!({
        "employee_id": employee_id,
        "memory_id": id,
        "status": "pending",
        "message": "记忆已提交为待核实状态，核实前不会注入对话上下文。"
    }))
}

pub(super) fn review(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["employee_id", "memory_id"])?;
    require_keys(object, &["employee_id", "memory_id"])?;
    let employee_id = required_str(object, "employee_id")?.to_owned();
    let memory_id = required_i64(object, "memory_id")?;
    authorize_review(ctx, &employee_id)?;
    let company = open_company(ctx)?;
    company
        .verify_memory(&employee_id, memory_id)
        .map_err(tool_error)?;
    audit(
        ctx,
        &employee_id,
        "memory.verify",
        Some(capabilities::MEMORY_VERIFY),
        Some(&format!("memory_id={memory_id}")),
    )?;
    Ok(json!({
        "employee_id": employee_id,
        "memory_id": memory_id,
        "status": "verified",
    }))
}

pub(super) fn supersede(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["employee_id", "old_memory_id", "new_memory_id"])?;
    require_keys(object, &["employee_id", "old_memory_id", "new_memory_id"])?;
    let employee_id = required_str(object, "employee_id")?.to_owned();
    parse_employee(&employee_id)?;
    let old_id = required_i64(object, "old_memory_id")?;
    let new_id = required_i64(object, "new_memory_id")?;
    if old_id == new_id {
        return Err(invalid("old_memory_id and new_memory_id must differ"));
    }
    authorize_manage(ctx, &employee_id, capabilities::MEMORY_SUPERSEDE)?;
    let company = open_company(ctx)?;
    company
        .supersede_memory(&employee_id, old_id, new_id)
        .map_err(tool_error)?;
    audit(
        ctx,
        &employee_id,
        "memory.supersede",
        Some(capabilities::MEMORY_SUPERSEDE),
        Some(&format!("old_memory_id={old_id} new_memory_id={new_id}")),
    )?;
    Ok(json!({
        "employee_id": employee_id,
        "old_memory_id": old_id,
        "new_memory_id": new_id,
        "status": "superseded",
    }))
}

pub(super) fn disable(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["action", "employee_id", "memory_id"])?;
    require_keys(object, &["action", "employee_id", "memory_id"])?;
    let action = required_str(object, "action")?;
    let disabled = match action {
        "disable" => true,
        "enable" => false,
        _ => return Err(invalid("action must be disable or enable")),
    };
    let employee_id = required_str(object, "employee_id")?.to_owned();
    parse_employee(&employee_id)?;
    let memory_id = required_i64(object, "memory_id")?;
    authorize_manage(ctx, &employee_id, capabilities::MEMORY_DISABLE)?;
    let company = open_company(ctx)?;
    company
        .set_memory_disabled(&employee_id, memory_id, disabled)
        .map_err(tool_error)?;
    let (action_name, status) = if disabled {
        ("memory.disable", "disabled")
    } else {
        ("memory.enable", "verified")
    };
    audit(
        ctx,
        &employee_id,
        action_name,
        Some(capabilities::MEMORY_DISABLE),
        Some(&format!("memory_id={memory_id}")),
    )?;
    Ok(json!({
        "employee_id": employee_id,
        "memory_id": memory_id,
        "status": status,
    }))
}

pub(super) fn forget(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["employee_id", "memory_id"])?;
    require_keys(object, &["employee_id", "memory_id"])?;
    let employee_id = required_str(object, "employee_id")?.to_owned();
    parse_employee(&employee_id)?;
    let memory_id = required_i64(object, "memory_id")?;
    authorize_manage(ctx, &employee_id, capabilities::MEMORY_FORGET)?;
    let company = open_company(ctx)?;
    let detail = company.directory().snapshot().ok().and_then(|snapshot| {
        let employee = parse_employee(&employee_id).ok()?;
        let node = snapshot.employee(&employee)?;
        let memory = node.memories.iter().find(|memory| memory.id == memory_id)?;
        Some(format!(
            "memory_id={memory_id} project={} module={}",
            memory.project, memory.module
        ))
    });
    company
        .forget_memory(&employee_id, memory_id)
        .map_err(tool_error)?;
    let detail = detail.unwrap_or_else(|| format!("memory_id={memory_id}"));
    audit(
        ctx,
        &employee_id,
        "memory.forget",
        Some(capabilities::MEMORY_FORGET),
        Some(&detail),
    )?;
    Ok(json!({
        "employee_id": employee_id,
        "memory_id": memory_id,
        "status": "forgotten",
    }))
}

pub(super) fn archive(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["action", "project"])?;
    require_keys(object, &["action", "project"])?;
    let action = required_str(object, "action")?;
    if !matches!(action, "archive" | "restore" | "purge") {
        return Err(invalid("action must be archive, restore or purge"));
    }
    let project = required_str(object, "project")?.to_owned();
    authorize_archive(ctx)?;
    let company = open_company(ctx)?;
    let affected = match action {
        "archive" => company.archive_project(&project).map_err(tool_error)?,
        "restore" => company.restore_project(&project).map_err(tool_error)?,
        _ => company
            .purge_archived_project(&project)
            .map_err(tool_error)?,
    };
    let action_name = match action {
        "archive" => "memory.archive",
        "restore" => "memory.restore",
        _ => "memory.purge",
    };
    audit(
        ctx,
        &project,
        action_name,
        Some(capabilities::MEMORY_ARCHIVE),
        Some(&format!("project={project} affected={affected}")),
    )?;
    Ok(json!({
        "action": action,
        "project": project,
        "affected": affected,
        "archived": action != "restore",
    }))
}

fn target_employee(
    ctx: &CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<String> {
    match optional_plain_string(object, "employee_id")? {
        Some(id) => {
            parse_employee(&id)?;
            Ok(id)
        }
        None => {
            if ctx.actor == "operator" {
                Err(invalid("employee_id is required for operator calls"))
            } else {
                Ok(ctx.actor.clone())
            }
        }
    }
}

fn authorize_read(ctx: &CompanyPermissionContext, target: &str) -> AgentResult<()> {
    if target == ctx.actor || ctx.actor == "operator" {
        return Ok(());
    }
    let capabilities = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?;
    if capabilities.contains(capabilities::PERMISSION_GRANT) {
        return Ok(());
    }
    if capabilities.contains(capabilities::MEMBER_READ_DEPARTMENT)
        && (ctx.org.is_reporting_ancestor(&ctx.actor, target)
            || ctx
                .org
                .is_department_supervisor_of(&ctx.permissions, &ctx.actor, target)
                .map_err(|error| tool_error(error.to_string()))?)
    {
        return Ok(());
    }
    Err(tool_error(AppError::new(
        ErrorCode::PermissionDenied,
        "只能查询自己或下属/本部门员工的长期记忆",
    )))
}

fn authorize_write_for(ctx: &CompanyPermissionContext, target: &str) -> AgentResult<()> {
    if target == ctx.actor {
        return Ok(());
    }
    authorize_manage(ctx, target, capabilities::MEMORY_VERIFY)
}

fn authorize_review(ctx: &CompanyPermissionContext, target: &str) -> AgentResult<()> {
    authorize_manage(ctx, target, capabilities::MEMORY_VERIFY)
}

fn authorize_manage(
    ctx: &CompanyPermissionContext,
    target: &str,
    capability: &str,
) -> AgentResult<()> {
    if ctx.actor == "operator" {
        return Ok(());
    }
    if target == ctx.actor {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "不能通过工具修改或核实自己的记忆，需由主管或操作者处理",
        )));
    }
    let capabilities = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?;
    if !capabilities.contains(capability) {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "缺少该记忆操作的能力",
        )));
    }
    let level = ctx
        .permissions
        .employee_level(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?
        .unwrap_or(DEFAULT_LEVEL);
    let supervised = ctx.org.is_reporting_ancestor(&ctx.actor, target)
        || ctx
            .org
            .is_department_supervisor_of(&ctx.permissions, &ctx.actor, target)
            .map_err(|error| tool_error(error.to_string()))?;
    if supervised || level >= LEVEL_BOSS || capabilities.contains(capabilities::PERMISSION_GRANT) {
        Ok(())
    } else {
        Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "只能操作下属或本部门员工的记忆",
        )))
    }
}

fn authorize_archive(ctx: &CompanyPermissionContext) -> AgentResult<()> {
    if ctx.actor == "operator" {
        return Ok(());
    }
    let capabilities = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?;
    if capabilities.contains(capabilities::MEMORY_ARCHIVE) {
        Ok(())
    } else {
        Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "只有总智能体或操作者可以归档/清理项目记忆",
        )))
    }
}

fn open_company(ctx: &CompanyPermissionContext) -> AgentResult<DirectoryCompany> {
    ctx.workspace.data_dir().map_err(tool_error)?;
    DirectoryCompany::open_at(&ctx.workspace.config_root).map_err(tool_error)
}

fn parse_employee(id: &str) -> AgentResult<graphite_company_model::EmployeeId> {
    graphite_company_model::EmployeeId::parse(id).map_err(|error| invalid(&error.to_string()))
}

fn memory_id_from_key(id: &str) -> Option<i64> {
    id.strip_prefix("memory-")?.parse().ok()
}

fn memory_json(employee_id: &str, memory: &EmployeeMemory) -> Value {
    let status = match memory.status {
        MemoryStatus::Pending => "pending",
        MemoryStatus::Verified => "verified",
        MemoryStatus::Superseded => "superseded",
        MemoryStatus::Disabled => "disabled",
    };
    json!({
        "employee_id": employee_id,
        "memory_id": memory.id,
        "project": memory.project,
        "module": memory.module,
        "summary": memory.summary,
        "evidence": memory.evidence,
        "status": status,
        "created_at": memory.created_at,
        "superseded_by": memory.superseded_by,
    })
}

fn matches_filters(memory: &EmployeeMemory, project: Option<&str>, module: Option<&str>) -> bool {
    project.is_none_or(|project| memory.project == project)
        && module.is_none_or(|module| memory.module == module)
}

fn memory_matches(memory: &EmployeeMemory, needle: &str) -> bool {
    memory.project.to_lowercase().contains(needle)
        || memory.module.to_lowercase().contains(needle)
        || memory.summary.to_lowercase().contains(needle)
        || memory.evidence.to_lowercase().contains(needle)
}

fn audit(
    ctx: &mut CompanyPermissionContext,
    target: &str,
    action: &str,
    capability: Option<&str>,
    detail: Option<&str>,
) -> AgentResult<()> {
    ctx.permissions
        .record_audit(&ctx.actor, target, action, capability, detail)
        .map_err(|error| tool_error(error.to_string()))
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(&format!("unknown argument {key}")));
    }
    Ok(())
}

fn require_keys(object: &Map<String, Value>, required: &[&str]) -> AgentResult<()> {
    if let Some(key) = required.iter().find(|key| !object.contains_key(**key)) {
        return Err(invalid(&format!("missing argument {key}")));
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn required_i64(object: &Map<String, Value>, key: &str) -> AgentResult<i64> {
    object
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| invalid(&format!("{key} must be an integer")))
}

fn optional_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<Option<&'a str>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() {
                Ok(None)
            } else {
                Ok(Some(value))
            }
        }
        Some(_) => Err(invalid(&format!("{key} must be a string"))),
    }
}

fn optional_plain_string(object: &Map<String, Value>, key: &str) -> AgentResult<Option<String>> {
    Ok(optional_str(object, key)?.map(ToOwned::to_owned))
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(message.into())
}

fn tool_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::InvalidArguments(error.to_string())
}
