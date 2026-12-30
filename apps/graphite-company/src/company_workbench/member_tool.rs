//! Native company member tools: query the employee directory, recruit trial
//! employees and update staff fields.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use pg_error::{AppError, ErrorCode};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, NullableField, Tool, ToolCall};
use serde_json::{Value, json};

use super::permission_policy::OrganizationPolicy;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::{DEFAULT_BOSS_ID, DEFAULT_LEVEL, LEVEL_BOSS, capabilities};

#[path = "member_tool_args.rs"]
mod member_tool_args;
use member_tool_args::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberOp {
    Query,
    Recruit,
    Update,
    Dismiss,
}

impl MemberOp {
    pub const ALL: [Self; 4] = [Self::Query, Self::Recruit, Self::Update, Self::Dismiss];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.member.query",
            Self::Recruit => "company.member.recruit",
            Self::Update => "company.member.update",
            Self::Dismiss => "company.member.dismiss",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::MEMBER_READ,
            Self::Recruit | Self::Dismiss => capabilities::MEMBER_MANAGE,
            Self::Update => capabilities::MEMBER_UPDATE,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Recruit | Self::Update | Self::Dismiss => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "Query the company employee directory: organization (root, departments, roles, staff), profiles list, or one employee profile."
            }
            Self::Recruit => {
                "Recruit a new trial employee into the company overview. Allocates the next GH-xxxx employee id, optionally sets manager, department, roles and skills. Requires company.member.manage."
            }
            Self::Update => {
                "Atomically update an active employee's profile fields (display_number, name, direction, acting, manager, department, roles, skills). Only provided fields change; requires company.member.update and authority over a lower-level subordinate/department employee; only L3 may edit their own profile."
            }
            Self::Dismiss => {
                "Soft-dismiss an active employee (辞退): keep the node, GH id, avatar, memories, tags and history, mark the employee departed, hide them from active rosters, and block further agent runtime for that employee. Cannot dismiss GH-0000, yourself, or a same/higher-level manager. Requires company.member.manage."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["organization", "list", "profile", "departed"], "description": "organization: root, departments, roles and staff; list: active profiles; profile: one employee (requires employee_id); departed: departed employees."},
                    "employee_id": {"type": "string", "description": "Employee id for action=profile."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Recruit => json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "direction": {"type": "string", "description": "Role direction or responsibility, e.g. 前端工程师."},
                    "acting": {"type": ["string", "null"], "description": "Optional acting duty."},
                    "manager_id": {"type": ["string", "null"], "description": "Optional manager employee id (GH-xxxx)."},
                    "department": {"type": ["string", "null"], "description": "Optional existing department name."},
                    "role_ids": {"type": "array", "items": {"type": "string"}, "description": "Optional existing role ids."},
                    "skills": {"type": "array", "items": {"type": "string"}, "description": "Optional skill ids."}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string"},
                    "display_number": {"type": "string", "description": "Recyclable display number (GH-xxxx); unique among active employees."},
                    "name": {"type": "string"},
                    "direction": {"type": "string"},
                    "acting": {"type": ["string", "null"]},
                    "manager_id": {"type": ["string", "null"]},
                    "department": {"type": ["string", "null"], "description": "Department name, or null to clear."},
                    "role_ids": {"type": "array", "items": {"type": "string"}},
                    "skills": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["employee_id"],
                "additionalProperties": false
            }),
            Self::Dismiss => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string"},
                    "reason": {"type": "string", "description": "Optional departure reason recorded in audit."}
                },
                "required": ["employee_id"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct MemberTool {
    op: MemberOp,
}

impl MemberTool {
    pub fn all() -> Vec<Self> {
        MemberOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: MemberOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for MemberTool {
    type Args = MemberArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.op.parameters()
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

    fn parse_args(&self, arguments: Value) -> AgentResult<MemberArgs> {
        match self.op {
            MemberOp::Query => serde_json::from_value::<MemberQueryArgs>(arguments)
                .map(MemberArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemberOp::Recruit => serde_json::from_value::<MemberRecruitArgs>(arguments)
                .map(MemberArgs::Recruit)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemberOp::Update => serde_json::from_value::<MemberUpdateArgs>(arguments)
                .map(MemberArgs::Update)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemberOp::Dismiss => serde_json::from_value::<MemberDismissArgs>(arguments)
                .map(MemberArgs::Dismiss)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: MemberArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match args {
            MemberArgs::Query(args) => query(ctx, &args)?,
            MemberArgs::Recruit(args) => recruit(ctx, &args)?,
            MemberArgs::Update(args) => update(ctx, &args)?,
            MemberArgs::Dismiss(args) => dismiss(ctx, &args)?,
        };
        Ok(ToolOutput::json(value))
    }
}

fn query(ctx: &CompanyPermissionContext, args: &MemberQueryArgs) -> AgentResult<Value> {
    let company = open_company(ctx)?;
    match args.action.trim() {
        "organization" => {
            let org = company.organization().map_err(tool_error)?;
            Ok(json!({"organization": org}))
        }
        "list" => {
            let profiles = company.profiles().map_err(tool_error)?;
            Ok(json!({"profiles": profiles}))
        }
        "profile" => {
            let id = required_text(args.employee_id.as_deref(), "employee_id")?;
            let profile = company.profile(id, false).map_err(tool_error)?;
            let org = company.organization().map_err(tool_error)?;
            let target_id = profile.employee_id.clone();
            let staff = org
                .staff
                .into_iter()
                .find(|staff| staff.employee_id == target_id)
                .map(|staff| staff.edit);
            Ok(json!({"profile": profile, "staff": staff}))
        }
        "departed" => {
            let snapshot = company.directory().snapshot().map_err(tool_error)?;
            let employees: Vec<_> = snapshot
                .employees
                .iter()
                .filter(|node| !pg_employee::directory::is_canvas_visible(node.profile.status))
                .map(|node| {
                    json!({
                        "employee_id": node.employee_id.to_string(),
                        "display_number": if node.profile.display_number.is_empty() {
                            node.employee_id.to_string()
                        } else {
                            node.profile.display_number.clone()
                        },
                        "name": node.profile.name,
                        "direction": node.profile.direction,
                        "department": node.profile.department.as_ref().map(|d| d.name.clone()),
                        "skills": node.profile.skills,
                        "status": "departed"
                    })
                })
                .collect();
            Ok(json!({"departed": employees}))
        }
        _ => Err(invalid(
            "unsupported action; valid actions: organization, list, profile, departed",
        )),
    }
}

fn recruit(ctx: &mut CompanyPermissionContext, args: &MemberRecruitArgs) -> AgentResult<Value> {
    let name = required_text(Some(args.name.as_str()), "name")?;
    let direction =
        optional_text(args.direction.as_deref(), "direction")?.unwrap_or_else(|| "员工".into());
    let acting = nullable_text(&args.acting, "acting")?;
    let manager_id = nullable_text(&args.manager_id, "manager_id")?;
    let department = nullable_text(&args.department, "department")?;
    let role_ids = optional_string_list(args.role_ids.as_ref(), "role_ids")?.unwrap_or_default();
    let skills = optional_string_list(args.skills.as_ref(), "skills")?.unwrap_or_default();
    let company = open_company(ctx)?;
    let org = company.organization().map_err(tool_error)?;
    validate_department(&org, department.as_deref())?;
    validate_roles(&org, &role_ids)?;
    validate_manager(&org, manager_id.as_deref(), None)?;
    let edit = StaffEdit {
        name: name.to_owned(),
        direction,
        acting,
        manager_id,
        role_ids,
        skills,
    };
    let employee_id = company.add_trial(&edit).map_err(tool_error)?;
    let mut detail = format!("name={name}");
    if let Some(department) = department.as_deref() {
        if let Err(error) = company.set_department(&employee_id, Some(department)) {
            return Err(tool_error(
                AppError::new(
                    ErrorCode::StorageIoError,
                    format!("员工 {employee_id} 已创建，但设置部门失败：{error}"),
                )
                .with_field("employee_id", employee_id.clone()),
            ));
        }
        detail.push_str(&format!(" department={department}"));
    }
    audit(ctx, &employee_id, "member.recruit", Some(&detail))?;
    refresh_org(ctx, &company);
    ensure_skill_documents(ctx, &company, &edit.skills);
    let profile = company.profile(&employee_id, false).map_err(tool_error)?;
    Ok(json!({"employee_id": employee_id, "profile": profile}))
}

fn update(ctx: &mut CompanyPermissionContext, args: &MemberUpdateArgs) -> AgentResult<Value> {
    let employee_id = required_text(Some(args.employee_id.as_str()), "employee_id")?.to_owned();
    let company = open_company(ctx)?;
    let org = company.organization().map_err(tool_error)?;
    let current = org
        .staff
        .iter()
        .find(|staff| staff.employee_id == employee_id)
        .cloned()
        .ok_or_else(|| invalid(&format!("unknown active employee {employee_id}")))?;
    authorize_update(ctx, &employee_id)?;
    let display_number = optional_text(args.display_number.as_deref(), "display_number")?;
    let expected = current.edit.clone();
    let mut edit = current.edit;
    let mut changed = Vec::new();
    if display_number.is_some() {
        changed.push("display_number");
    }
    if let Some(name) = optional_text(args.name.as_deref(), "name")? {
        edit.name = name;
        changed.push("name");
    }
    if let Some(direction) = optional_text(args.direction.as_deref(), "direction")? {
        edit.direction = direction;
        changed.push("direction");
    }
    if let Some(acting) = nullable_field(&args.acting, "acting")? {
        validate_optional_text(acting.as_deref(), "acting")?;
        edit.acting = acting;
        changed.push("acting");
    }
    if let Some(manager_id) = nullable_field(&args.manager_id, "manager_id")? {
        validate_manager(&org, manager_id.as_deref(), Some(&employee_id))?;
        edit.manager_id = manager_id;
        changed.push("manager_id");
    }
    if let Some(role_ids) = nullable_list(&args.role_ids, "role_ids")? {
        validate_roles(&org, &role_ids)?;
        edit.role_ids = role_ids;
        changed.push("role_ids");
    }
    if let Some(skills) = nullable_list(&args.skills, "skills")? {
        edit.skills = skills;
        changed.push("skills");
    }
    let department_change = nullable_field(&args.department, "department")?;
    if department_change.is_some() {
        changed.push("department");
    }
    if let Some(department) = department_change.as_ref()
        && let Some(name) = department.as_deref()
    {
        validate_department(&org, Some(name))?;
    }
    if changed.is_empty() {
        return Err(invalid("at least one update field is required"));
    }
    let department_patch = department_change.as_ref().map(|value| value.as_deref());
    let profile = company
        .update_profile(
            &employee_id,
            &expected,
            &edit,
            display_number.as_deref(),
            department_patch,
        )
        .map_err(tool_error)?;
    let mut detail = format!("fields={}", changed.join(","));
    if let Some(display_number) = &display_number {
        detail.push_str(&format!(" display_number={display_number}"));
    }
    audit_with_capability(
        ctx,
        &employee_id,
        "member.update",
        capabilities::MEMBER_UPDATE,
        Some(&detail),
    )?;
    refresh_org(ctx, &company);
    ensure_skill_documents(ctx, &company, &edit.skills);
    let org = company.organization().map_err(tool_error)?;
    let staff = org
        .staff
        .into_iter()
        .find(|staff| staff.employee_id == employee_id)
        .map(|staff| staff.edit);
    Ok(json!({"employee_id": employee_id, "profile": profile, "staff": staff}))
}

fn dismiss(ctx: &mut CompanyPermissionContext, args: &MemberDismissArgs) -> AgentResult<Value> {
    let employee_id = required_text(Some(args.employee_id.as_str()), "employee_id")?.to_owned();
    let reason = optional_text(args.reason.as_deref(), "reason")?;
    if employee_id == ctx.actor {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "不能辞退自己",
        )));
    }
    let level = ctx
        .permissions
        .employee_level(&employee_id)
        .map_err(tool_error)?
        .unwrap_or(DEFAULT_LEVEL);
    if employee_id == DEFAULT_BOSS_ID || level >= LEVEL_BOSS {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "不能辞退总智能体或同级管理角色",
        )));
    }
    let company = open_company(ctx)?;
    let org = company.organization().map_err(tool_error)?;
    let name = org
        .staff
        .iter()
        .find(|staff| staff.employee_id == employee_id)
        .map(|staff| staff.edit.name.clone())
        .ok_or_else(|| invalid(&format!("unknown active employee {employee_id}")))?;
    company.dismiss_employee(&employee_id).map_err(tool_error)?;
    let detail = match reason.as_deref() {
        Some(reason) => format!("name={name} reason={reason}"),
        None => format!("name={name}"),
    };
    audit(ctx, &employee_id, "member.dismiss", Some(&detail))?;
    refresh_org(ctx, &company);
    Ok(json!({
        "employee_id": employee_id,
        "name": name,
        "status": "departed",
        "dismissed": true,
        "reason": reason
    }))
}

fn authorize_update(ctx: &CompanyPermissionContext, target: &str) -> AgentResult<()> {
    if ctx.actor == "operator" {
        return Ok(());
    }
    let capabilities = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?;
    if !capabilities.contains(capabilities::MEMBER_UPDATE) {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "缺少修改员工档案的能力",
        )));
    }
    let actor_level = ctx
        .permissions
        .employee_level(&ctx.actor)
        .map_err(|error| tool_error(error.to_string()))?
        .unwrap_or(DEFAULT_LEVEL);
    if target == ctx.actor {
        return if actor_level >= LEVEL_BOSS {
            Ok(())
        } else {
            Err(tool_error(AppError::new(
                ErrorCode::PermissionDenied,
                "只有 L3 总智能体可以修改自己的档案",
            )))
        };
    }
    let target_level = ctx
        .permissions
        .employee_level(target)
        .map_err(|error| tool_error(error.to_string()))?
        .unwrap_or(DEFAULT_LEVEL);
    if actor_level <= target_level {
        return Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "只能修改比自己等级低的员工",
        )));
    }
    let supervised = ctx.org.is_reporting_ancestor(&ctx.actor, target)
        || ctx
            .org
            .is_department_supervisor_of(&ctx.permissions, &ctx.actor, target)
            .map_err(|error| tool_error(error.to_string()))?;
    if supervised
        || actor_level >= LEVEL_BOSS
        || capabilities.contains(capabilities::PERMISSION_GRANT)
    {
        Ok(())
    } else {
        Err(tool_error(AppError::new(
            ErrorCode::PermissionDenied,
            "只能修改下属或本部门员工的档案",
        )))
    }
}

fn open_company(ctx: &CompanyPermissionContext) -> AgentResult<DirectoryCompany> {
    ctx.workspace.data_dir().map_err(tool_error)?;
    DirectoryCompany::open_at(&ctx.workspace.config_root)
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error)))
}

fn refresh_org(ctx: &mut CompanyPermissionContext, company: &DirectoryCompany) {
    if let Ok(snapshot) = company.directory().snapshot() {
        ctx.org = OrganizationPolicy::from_snapshot(&snapshot);
    }
}

fn ensure_skill_documents(
    ctx: &CompanyPermissionContext,
    company: &DirectoryCompany,
    skills: &[String],
) {
    if skills.is_empty() {
        return;
    }
    let labels = company
        .directory()
        .snapshot()
        .map(|snapshot| snapshot.meta.skill_labels)
        .unwrap_or_default();
    for skill in skills {
        let label = labels.get(skill).and_then(|value| value.as_deref());
        if let Err(error) =
            super::skill_store::ensure_skill(&ctx.workspace.config_root, skill, label)
        {
            log::warn!(target: "company.member", "ensure skill document failed for {skill}: {error}");
        }
    }
}

fn audit(
    ctx: &mut CompanyPermissionContext,
    target: &str,
    action: &str,
    detail: Option<&str>,
) -> AgentResult<()> {
    ctx.permissions
        .record_audit(
            &ctx.actor,
            target,
            action,
            Some(capabilities::MEMBER_MANAGE),
            detail,
        )
        .map_err(tool_error)
}

fn audit_with_capability(
    ctx: &mut CompanyPermissionContext,
    target: &str,
    action: &str,
    capability: &str,
    detail: Option<&str>,
) -> AgentResult<()> {
    ctx.permissions
        .record_audit(&ctx.actor, target, action, Some(capability), detail)
        .map_err(tool_error)
}

fn validate_department(
    org: &pg_employee::directory::compat::Organization,
    department: Option<&str>,
) -> AgentResult<()> {
    let Some(department) = department else {
        return Ok(());
    };
    if org.departments.iter().any(|item| item.name == department) {
        return Ok(());
    }
    let available = org
        .departments
        .iter()
        .map(|item| item.name.as_str())
        .collect::<Vec<_>>()
        .join("、");
    Err(invalid(&format!(
        "unknown department `{department}`; available: {available}"
    )))
}

fn validate_roles(
    org: &pg_employee::directory::compat::Organization,
    role_ids: &[String],
) -> AgentResult<()> {
    for role in role_ids {
        if !org.roles.iter().any(|item| item.id == *role) {
            return Err(invalid(&format!("unknown role id `{role}`")));
        }
    }
    Ok(())
}

fn validate_manager(
    org: &pg_employee::directory::compat::Organization,
    manager_id: Option<&str>,
    employee_id: Option<&str>,
) -> AgentResult<()> {
    let Some(manager_id) = manager_id else {
        return Ok(());
    };
    if employee_id == Some(manager_id) {
        return Err(invalid("manager_id cannot be the employee itself"));
    }
    if !org
        .staff
        .iter()
        .any(|staff| staff.employee_id == manager_id)
    {
        return Err(invalid(&format!("unknown active manager `{manager_id}`")));
    }
    Ok(())
}

fn validate_optional_text(value: Option<&str>, key: &str) -> AgentResult<()> {
    if value.is_some_and(|value| value.trim().is_empty()) {
        return Err(invalid(&format!(
            "{key} must be a non-empty string or null"
        )));
    }
    Ok(())
}

fn required_text<'a>(value: Option<&'a str>, key: &str) -> AgentResult<&'a str> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_text(value: Option<&str>, key: &str) -> AgentResult<Option<String>> {
    match value {
        None => Ok(None),
        Some(value) => Ok(Some(required_text(Some(value), key)?.to_owned())),
    }
}

fn nullable_text(field: &NullableField<String>, key: &str) -> AgentResult<Option<String>> {
    match &field.0 {
        None | Some(None) => Ok(None),
        Some(Some(value)) => Ok(Some(required_text(Some(value.as_str()), key)?.to_owned())),
    }
}

/// `None` means the field was absent; `Some(None)` means explicitly cleared.
fn nullable_field(field: &NullableField<String>, key: &str) -> AgentResult<Option<Option<String>>> {
    match &field.0 {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(value)) => Ok(Some(Some(
            required_text(Some(value.as_str()), key)?.to_owned(),
        ))),
    }
}

fn optional_string_list(
    values: Option<&Vec<String>>,
    key: &str,
) -> AgentResult<Option<Vec<String>>> {
    let Some(values) = values else {
        return Ok(None);
    };
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        result.push(required_text(Some(value.as_str()), key)?.to_owned());
    }
    Ok(Some(result))
}

fn nullable_list(
    field: &NullableField<Vec<String>>,
    key: &str,
) -> AgentResult<Option<Vec<String>>> {
    match &field.0 {
        None => Ok(None),
        Some(None) => Ok(Some(Vec::new())),
        Some(Some(values)) => {
            let mut result = Vec::with_capacity(values.len());
            for value in values {
                result.push(required_text(Some(value.as_str()), key)?.to_owned());
            }
            Ok(Some(result))
        }
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.member: {message}"))
}

fn tool_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::ToolFailed {
        name: "company.member".into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
#[path = "member_tool_tests.rs"]
mod tests;
