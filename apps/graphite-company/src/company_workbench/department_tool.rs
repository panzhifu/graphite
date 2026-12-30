//! Company department tools backed by department nodes on the company canvas.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, ErrorCode};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, NullableField, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum DepartmentArgs {
    Query(DepartmentQueryArgs),
    Create(DepartmentCreateArgs),
    Update(DepartmentUpdateArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepartmentQueryArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepartmentCreateArgs {
    pub name: String,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<i64>")]
    pub parent_id: NullableField<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepartmentUpdateArgs {
    pub department_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<i64>")]
    pub parent_id: NullableField<i64>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub supervisor: NullableField<String>,
}

impl Tool<CompanyPermissionContext> for DepartmentTool {
    type Args = DepartmentArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        match self.op {
            DepartmentOp::Query => schema_for_type::<DepartmentQueryArgs>(),
            DepartmentOp::Create => schema_for_type::<DepartmentCreateArgs>(),
            DepartmentOp::Update => schema_for_type::<DepartmentUpdateArgs>(),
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

    fn parse_args(&self, arguments: Value) -> AgentResult<DepartmentArgs> {
        match self.op {
            DepartmentOp::Query => serde_json::from_value::<DepartmentQueryArgs>(arguments)
                .map(DepartmentArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            DepartmentOp::Create => serde_json::from_value::<DepartmentCreateArgs>(arguments)
                .map(DepartmentArgs::Create)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            DepartmentOp::Update => serde_json::from_value::<DepartmentUpdateArgs>(arguments)
                .map(DepartmentArgs::Update)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: DepartmentArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match args {
            DepartmentArgs::Query(args) => query(ctx, &args)?,
            DepartmentArgs::Create(args) => create(ctx, &args)?,
            DepartmentArgs::Update(args) => update(ctx, &args)?,
        };
        Ok(ToolOutput::json(value))
    }
}

fn query(ctx: &CompanyPermissionContext, args: &DepartmentQueryArgs) -> AgentResult<Value> {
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
    match args.action.trim() {
        "list" => {
            let mut departments = company_info.departments;
            departments.sort_by_key(|department| department.id);
            let items: Vec<_> = departments.iter().map(entry).collect();
            Ok(json!({"departments": items}))
        }
        "get" => {
            let id = args
                .department_id
                .filter(|id| *id > 0)
                .ok_or_else(|| invalid("department_id must be a positive integer"))?;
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

fn create(ctx: &mut CompanyPermissionContext, args: &DepartmentCreateArgs) -> AgentResult<Value> {
    let name = args.name.trim().to_owned();
    if name.is_empty() {
        return Err(invalid("name must be a non-empty string"));
    }
    let parent = parent_value(&args.parent_id)?;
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

fn update(ctx: &mut CompanyPermissionContext, args: &DepartmentUpdateArgs) -> AgentResult<Value> {
    let id = args.department_id;
    if id <= 0 {
        return Err(invalid("department_id must be a positive integer"));
    }
    let company = open_company(ctx)?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error.to_string())))?;
    let current = snapshot
        .department(id)
        .cloned()
        .ok_or_else(|| invalid(&format!("unknown department_id: {id}")))?;
    let name = match args.name.as_deref() {
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                return Err(invalid("name must be a non-empty string"));
            }
            value.to_owned()
        }
        None => current.name.clone(),
    };
    let parent = if args.parent_id.is_missing() {
        current.parent_id
    } else {
        parent_value(&args.parent_id)?
    };
    if name != current.name || parent != current.parent_id {
        company
            .edit_department(id, &name, parent)
            .map_err(|error| directory_error("update department", error))?;
    }
    let supervisor_changed = if args.supervisor.is_missing() {
        false
    } else {
        let supervisor = if args.supervisor.is_null() {
            None
        } else {
            Some(
                args.supervisor
                    .value()
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| invalid("supervisor must be an employee id or null"))?,
            )
        };
        company
            .set_department_supervisor(id, supervisor)
            .map_err(|error| directory_error("set department supervisor", error))?;
        true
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

fn parent_value(value: &NullableField<i64>) -> AgentResult<Option<i64>> {
    if value.is_missing() || value.is_null() {
        return Ok(None);
    }
    value
        .value()
        .copied()
        .filter(|id| *id > 0)
        .map(Some)
        .ok_or_else(|| invalid("parent_id must be a positive integer or null"))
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
