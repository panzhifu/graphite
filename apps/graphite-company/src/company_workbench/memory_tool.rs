//! Employee long-term memory tools backed by the company overview memory
//! ledger and `pg-agent-core::Knowledge` retrieval. Agents may search readable
//! memories, propose pending memories, and let a higher-level supervisor verify
//! subordinate proposals; pending entries never enter conversation context.

use graphite_company_model::{EmployeeMemory, MemoryStatus};
use pg_agent_core::{
    AgentError, AgentResult, KnowledgeKind, KnowledgeQuery, SessionId, ToolRisk, ToolSpec,
};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, ErrorCode};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::{DEFAULT_LEVEL, LEVEL_BOSS, capabilities};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryOp {
    Query,
    Propose,
    Review,
}

impl MemoryOp {
    pub const ALL: [Self; 3] = [Self::Query, Self::Propose, Self::Review];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.memory.query",
            Self::Propose => "company.memory.propose",
            Self::Review => "company.memory.review",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::MEMORY_READ,
            Self::Propose => capabilities::MEMORY_PROPOSE,
            Self::Review => capabilities::MEMORY_VERIFY,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Propose | Self::Review => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "Search or inspect an employee's long-term memories. Verified active memories are ranked with the framework Knowledge retrieval; pending memories are not injected into conversations until verified. Querying another employee requires department or boss read authority."
            }
            Self::Propose => {
                "Propose a new long-term memory (project, module, summary, evidence) for the current employee or a subordinate. The entry is saved as pending and requires a supervisor or human to verify it before it can be recalled."
            }
            Self::Review => {
                "Verify a subordinate employee's pending memory by memory_id. Requires company.memory.verify and cannot verify one's own memory. Verified memories become eligible for Knowledge recall."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["search", "get"]},
                    "employee_id": {"type": "string", "description": "Optional target employee id; defaults to the calling employee."},
                    "query": {"type": "string", "description": "Search text ranked by the Knowledge retrieval layer."},
                    "project": {"type": "string", "description": "Optional project filter."},
                    "module": {"type": "string", "description": "Optional module filter."},
                    "status": {"type": "string", "enum": ["verified", "pending", "all"], "description": "Status filter for search; defaults to verified."},
                    "memory_id": {"type": "integer", "minimum": 1, "description": "Memory id for action=get."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Propose => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string", "description": "Optional target employee id; defaults to the calling employee."},
                    "project": {"type": "string"},
                    "module": {"type": "string"},
                    "summary": {"type": "string", "description": "Concise verified conclusion to remember."},
                    "evidence": {"type": "string", "description": "Supporting evidence or source reference."}
                },
                "required": ["project", "module", "summary", "evidence"],
                "additionalProperties": false
            }),
            Self::Review => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string"},
                    "memory_id": {"type": "integer", "minimum": 1}
                },
                "required": ["employee_id", "memory_id"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct MemoryTool {
    op: MemoryOp,
}

impl MemoryTool {
    pub fn all() -> Vec<Self> {
        MemoryOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: MemoryOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for MemoryTool {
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
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let value = match self.op {
            MemoryOp::Query => query(ctx, object)?,
            MemoryOp::Propose => propose(ctx, object)?,
            MemoryOp::Review => review(ctx, object)?,
        };
        serde_json::to_string(&value)
            .map_err(|error| invalid(&format!("serialize result: {error}")))
    }
}

fn query(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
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
            if !matches!(status, "verified" | "pending" | "all") {
                return Err(invalid("status must be verified, pending or all"));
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
            let mut rows = Vec::new();
            if status != "pending" {
                let knowledge = super::knowledge::knowledge_for_employee(
                    &ctx.workspace.config_root,
                    &employee_id,
                );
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
            Ok(json!({"employee_id": employee_id, "memory": value}))
        }
        other => Err(invalid(&format!("unknown action {other}"))),
    }
}

fn propose(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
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

fn review(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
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
    authorize_review(ctx, target)
}

fn authorize_review(ctx: &CompanyPermissionContext, target: &str) -> AgentResult<()> {
    if ctx.actor == "operator" {
        return Ok(());
    }
    if target == ctx.actor {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "不能核实或代写自己的记忆，需由主管或操作者核实",
        )));
    }
    let capabilities = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?;
    if !capabilities.contains(capabilities::MEMORY_VERIFY) {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "缺少核实记忆的能力",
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
            "只能核实下属或本部门员工的记忆",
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

#[cfg(test)]
#[path = "memory_tool_tests.rs"]
mod tests;
