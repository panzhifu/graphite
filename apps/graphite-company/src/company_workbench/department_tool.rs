//! Company department tools backed by department nodes on the company canvas.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, ErrorCode};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::canvas_task_repository::CanvasTaskRepository;
use super::ledger::TaskLedger;
use super::permission_policy::OrganizationPolicy;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepartmentOp {
    Query,
    Create,
    Update,
}

impl DepartmentOp {
    pub const ALL: [Self; 3] = [Self::Query, Self::Create, Self::Update];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.department.query",
            Self::Create => "company.department.create",
            Self::Update => "company.department.update",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::MEMBER_READ,
            Self::Create | Self::Update => capabilities::MEMBER_MANAGE,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Create | Self::Update => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "List or inspect company department nodes with supervisor, roles, member counts and open task counts."
            }
            Self::Create => {
                "Create a department node on the company canvas. Requires company.member.manage."
            }
            Self::Update => {
                "Update a department node's name, parent department and supervisor. Requires company.member.manage."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "get"]},
                    "department_id": {"type": "integer", "minimum": 1}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Create => json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "parent_id": {"type": ["integer", "null"], "minimum": 1}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "department_id": {"type": "integer", "minimum": 1},
                    "name": {"type": "string"},
                    "parent_id": {"type": ["integer", "null"], "minimum": 1},
                    "supervisor": {"type": ["string", "null"]}
                },
                "required": ["department_id"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct DepartmentTool {
    op: DepartmentOp,
}

impl DepartmentTool {
    pub fn all() -> Vec<Self> {
        DepartmentOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: DepartmentOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for DepartmentTool {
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
            DepartmentOp::Query => query(ctx, object)?,
            DepartmentOp::Create => create(ctx, object)?,
            DepartmentOp::Update => update(ctx, object)?,
        };
        serde_json::to_string(&value)
            .map_err(|error| invalid(&format!("serialize result: {error}")))
    }
}

fn query(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["action", "department_id"])?;
    let company = open_company(ctx)?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error.to_string())))?;
    let company_info = company
        .organization()
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error)))?;
    let repository = CanvasTaskRepository::open_in_workspace(&ctx.workspace).map_err(tool_error)?;
    let tasks = TaskLedger::new(repository).list().map_err(tool_error)?;
    let entry = |department: &pg_employee::directory::compat::Department| {
        let open_tasks = tasks
            .iter()
            .filter(|task| {
                !task.status().is_terminal()
                    && task
                        .department_id()
                        .and_then(|id| id.as_str().parse::<i64>().ok())
                        == Some(department.id)
            })
            .count();
        let roles: Vec<_> = company_info
            .roles
            .iter()
            .filter(|role| role.department_id == department.id)
            .map(|role| json!({"id": role.id, "title": role.title}))
            .collect();
        json!({
            "department_id": department.id,
            "name": department.name,
            "parent_id": department.parent_id,
            "supervisor_employee_id": department.supervisor_employee_id,
            "roles": roles,
            "member_count": snapshot.employees.iter().filter(|employee| {
                employee.profile.department.as_ref().map(|dept| dept.id) == Some(department.id)
            }).count(),
            "open_task_count": open_tasks,
        })
    };
    match required_str(object, "action")? {
        "list" => {
            let mut departments = company_info.departments;
            departments.sort_by_key(|department| department.id);
            let items: Vec<_> = departments.iter().map(entry).collect();
            Ok(json!({"departments": items}))
        }
        "get" => {
            let id = required_department_id(object)?;
            let department = company_info
                .departments
                .iter()
                .find(|department| department.id == id)
                .ok_or_else(|| invalid(&format!("unknown department_id: {id}")))?;
            Ok(json!({"department": entry(department)}))
        }
        _ => Err(invalid("unsupported action")),
    }
}

fn create(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["name", "parent_id"])?;
    let name = required_str(object, "name")?.to_owned();
    let parent = optional_parent(object)?;
    let company = open_company(ctx)?;
    let id = company
        .add_department(&name, parent)
        .map_err(|error| directory_error("create department", error))?;
    record_audit(
        ctx,
        &format!("department:{id}"),
        "department.create",
        &format!("name={name} parent={parent:?}"),
    )?;
    refresh_org(ctx, &company)?;
    Ok(json!({"department_id": id, "name": name, "parent_id": parent}))
}

fn update(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(
        object,
        &["department_id", "name", "parent_id", "supervisor"],
    )?;
    let id = required_department_id(object)?;
    let company = open_company(ctx)?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error.to_string())))?;
    let current = snapshot
        .department(id)
        .cloned()
        .ok_or_else(|| invalid(&format!("unknown department_id: {id}")))?;
    let name = match object.get("name") {
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid("name must be a non-empty string"))?
            .to_owned(),
        None => current.name.clone(),
    };
    let parent = if object.contains_key("parent_id") {
        optional_parent(object)?
    } else {
        current.parent_id
    };
    if name != current.name || parent != current.parent_id {
        company
            .edit_department(id, &name, parent)
            .map_err(|error| directory_error("update department", error))?;
    }
    let supervisor_changed = if let Some(value) = object.get("supervisor") {
        let supervisor = match value {
            Value::Null => None,
            Value::String(raw) if !raw.trim().is_empty() => Some(raw.trim()),
            _ => return Err(invalid("supervisor must be an employee id or null")),
        };
        company
            .set_department_supervisor(id, supervisor)
            .map_err(|error| directory_error("set department supervisor", error))?;
        true
    } else {
        false
    };
    record_audit(
        ctx,
        &format!("department:{id}"),
        "department.update",
        &format!("name={name} parent={parent:?} supervisor_changed={supervisor_changed}"),
    )?;
    refresh_org(ctx, &company)?;
    Ok(json!({
        "department_id": id,
        "name": name,
        "parent_id": parent,
        "supervisor_changed": supervisor_changed
    }))
}

fn open_company(ctx: &CompanyPermissionContext) -> AgentResult<DirectoryCompany> {
    DirectoryCompany::open_at(&ctx.workspace.config_root)
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error)))
}

fn refresh_org(ctx: &mut CompanyPermissionContext, company: &DirectoryCompany) -> AgentResult<()> {
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error.to_string())))?;
    ctx.org = OrganizationPolicy::from_snapshot(&snapshot);
    Ok(())
}

fn record_audit(
    ctx: &mut CompanyPermissionContext,
    target: &str,
    action: &str,
    detail: &str,
) -> AgentResult<()> {
    ctx.permissions
        .record_audit(
            &ctx.actor,
            target,
            action,
            Some(capabilities::MEMBER_MANAGE),
            Some(detail),
        )
        .map_err(tool_error)
}

fn optional_parent(object: &Map<String, Value>) -> AgentResult<Option<i64>> {
    match object.get("parent_id") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .filter(|id| *id > 0)
            .map(Some)
            .ok_or_else(|| invalid("parent_id must be a positive integer or null")),
    }
}

fn required_department_id(object: &Map<String, Value>) -> AgentResult<i64> {
    object
        .get("department_id")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or_else(|| invalid("department_id must be a positive integer"))
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("unexpected argument field"));
    }
    Ok(())
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.department: {message}"))
}

fn directory_error(context: &str, error: String) -> AgentError {
    tool_error(AppError::new(
        ErrorCode::CommandRejected,
        format!("{context}: {error}"),
    ))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "company.department".into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::company_tools::{CompanyRuntime, CompanyToolRegistry};
    use crate::company_workbench::permission_policy::PermissionAccess;
    use pg_employee::directory::compat::StaffEdit;
    use pg_tool_runtime::ToolRegistry;

    fn call(
        runtime: &CompanyRuntime,
        ctx: &mut CompanyPermissionContext,
        name: &str,
        arguments: Value,
    ) -> AgentResult<Value> {
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let output =
            runtime
                .registry
                .runtime()
                .execute(&runtime.access, name, ctx, &call, &arguments)?;
        Ok(serde_json::from_str(&output).unwrap())
    }

    #[test]
    fn department_tools_manage_nodes_and_supervisor() {
        let dir = tempfile::tempdir().unwrap();
        let _directory = pg_employee::directory::EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "总智能体".into(),
                direction: "管理".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        drop(company);
        let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
        let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
            .unwrap()
            .context;
        let created = call(
            &runtime,
            &mut ctx,
            "company.department.create",
            json!({"name": "研发部"}),
        )
        .unwrap();
        let id = created["department_id"].as_i64().unwrap();
        let child = call(
            &runtime,
            &mut ctx,
            "company.department.create",
            json!({"name": "平台组", "parent_id": id}),
        )
        .unwrap();
        assert_eq!(child["parent_id"], id);
        let updated = call(
            &runtime,
            &mut ctx,
            "company.department.update",
            json!({"department_id": id, "name": "研发中心", "supervisor": "GH-0001"}),
        )
        .unwrap();
        assert_eq!(updated["name"], "研发中心");
        let queried = call(
            &runtime,
            &mut ctx,
            "company.department.query",
            json!({"action": "get", "department_id": id}),
        )
        .unwrap();
        assert_eq!(queried["department"]["supervisor_employee_id"], "GH-0001");
        assert_eq!(queried["department"]["name"], "研发中心");
        let listed = call(
            &runtime,
            &mut ctx,
            "company.department.query",
            json!({"action": "list"}),
        )
        .unwrap();
        assert_eq!(listed["departments"].as_array().unwrap().len(), 2);
        let audit = ctx.permissions.audit(20).unwrap();
        assert!(
            audit
                .iter()
                .any(|entry| entry.action == "department.create")
        );
        assert!(
            audit
                .iter()
                .any(|entry| entry.action == "department.update")
        );
        let _ = (CompanyToolRegistry::new(), PermissionAccess::operator());
        let _: &ToolRegistry<CompanyPermissionContext, PermissionAccess> =
            runtime.registry.runtime();
    }
}
