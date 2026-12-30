//! Native `company.permission` tool backed by the company permission store
//! and hierarchy policy. This is the first company tool wired through the
//! unified tool runtime.

use pg_agent_core::{AgentError, AgentResult, SessionEvent, ToolRisk};
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_policy::{
    OrganizationPolicy, clear_department_override as policy_clear_department_override,
    clear_override, set_department_override as policy_set_department_override, set_employee_level,
    set_override, validate_department_supervisor,
};
use super::permissions::{CompanyPermissions, OverrideEffect};
use super::workspace_store::CompanyWorkspace;

pub const NAME: &str = "company.permission";
const CAPABILITY: &str = "company.permission.grant_department";

/// Host context for permission tools. `actor` is the authenticated employee
/// (or `operator`) taken from the caller, never from tool arguments.
pub struct CompanyPermissionContext {
    pub actor: String,
    pub permissions: CompanyPermissions,
    pub org: OrganizationPolicy,
    pub workspace: CompanyWorkspace,
    /// Optional sink for log-only session events emitted by tools (e.g.
    /// sandbox mode switches) that the host appends to its Session.
    pub session_events: Option<std::sync::Arc<std::sync::Mutex<Vec<SessionEvent>>>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PermissionArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Employee id (GH-xxxx).")]
    pub employee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Capability atom such as company.task.assign.")]
    pub capability: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Department supervisor employee id, or null to clear.")]
    pub supervisor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

impl CompanyPermissionContext {
    pub fn effective_capabilities(
        &self,
        employee_id: &str,
    ) -> pg_error::AppResult<std::collections::BTreeSet<String>> {
        super::permission_policy::effective_capabilities(&self.permissions, &self.org, employee_id)
    }
}

pub struct CompanyPermissionTool;

impl Tool<CompanyPermissionContext> for CompanyPermissionTool {
    type Args = PermissionArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Manage company permission levels, capability grants/revocations, department-scoped grants, department supervisors and audit records. Valid actions: list_levels; employee (employee); set_level (employee, level); grant/revoke (employee, capability); clear_override (employee, capability); department (department_id); grant_to_department/revoke_from_department (department_id, capability); clear_department_override (department_id, capability); set_supervisor (department_id, supervisor); audit (optional limit). Department overrides cover the department subtree and require operator or Boss level.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "list_levels",
                        "employee",
                        "set_level",
                        "grant",
                        "revoke",
                        "clear_override",
                        "department",
                        "grant_to_department",
                        "revoke_from_department",
                        "clear_department_override",
                        "set_supervisor",
                        "audit"
                    ],
                    "description": "list_levels: all levels and capabilities; employee: effective level/capabilities/overrides for one employee (requires employee); set_level: set employee level (requires employee, level); grant/revoke: override one capability for one employee (requires employee, capability); clear_override: remove employee capability override (requires employee, capability); department: department overrides and members (requires department_id); grant_to_department/revoke_from_department: override one capability for a whole department subtree (requires department_id, capability); clear_department_override: remove department override (requires department_id, capability); set_supervisor: set/clear department supervisor (requires department_id, supervisor may be null); audit: recent permission audit entries (optional limit, default 50, max 500)."
                },
                "employee": {
                    "type": "string",
                    "description": "Employee id (GH-xxxx). Required for actions employee, set_level, grant, revoke, clear_override."
                },
                "level": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 3,
                    "description": "Permission level for action=set_level (1 employee, 2 department head, 3 boss)."
                },
                "capability": {
                    "type": "string",
                    "description": "Capability atom such as company.task.assign. Required for grant, revoke and clear_override."
                },
                "department_id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Department id. Required for department, grant_to_department, revoke_from_department, clear_department_override and set_supervisor."
                },
                "supervisor": {
                    "type": ["string", "null"],
                    "description": "Department supervisor employee id (GH-xxxx), or null to clear. Required for action=set_supervisor."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 500,
                    "description": "Maximum audit entries returned by action=audit."
                }
            },
            "required": ["action"],
            "oneOf": [
                {"properties": {"action": {"enum": ["list_levels"]}}, "required": ["action"]},
                {"properties": {"action": {"enum": ["employee"]}}, "required": ["action", "employee"]},
                {"properties": {"action": {"enum": ["set_level"]}}, "required": ["action", "employee", "level"]},
                {"properties": {"action": {"enum": ["grant", "revoke"]}}, "required": ["action", "employee", "capability"]},
                {"properties": {"action": {"enum": ["clear_override"]}}, "required": ["action", "employee", "capability"]},
                {"properties": {"action": {"enum": ["department"]}}, "required": ["action", "department_id"]},
                {"properties": {"action": {"enum": ["grant_to_department", "revoke_from_department", "clear_department_override"]}}, "required": ["action", "department_id", "capability"]},
                {"properties": {"action": {"enum": ["set_supervisor"]}}, "required": ["action", "department_id", "supervisor"]},
                {"properties": {"action": {"enum": ["audit"]}}, "required": ["action"]}
            ],
            "additionalProperties": false
        })
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(CAPABILITY).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: PermissionArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        execute(ctx, args).map(ToolOutput::json)
    }
}

fn execute(ctx: &mut CompanyPermissionContext, args: PermissionArgs) -> AgentResult<Value> {
    let action = args.action.trim();
    let result = match action {
        "list_levels" => {
            let levels = ctx.permissions.levels().map_err(tool_error)?;
            json!({
                "levels": levels.into_iter().map(|level| json!({
                    "level": level.level,
                    "name": level.name,
                    "capabilities": level.capabilities,
                })).collect::<Vec<_>>()
            })
        }
        "employee" => {
            let employee = required_field(&args.employee, "employee")?;
            let level = ctx
                .permissions
                .employee_level(employee)
                .map_err(tool_error)?;
            let effective = ctx.effective_capabilities(employee).map_err(tool_error)?;
            let overrides = ctx.permissions.overrides(employee).map_err(tool_error)?;
            let department_id = ctx
                .org
                .member(employee)
                .and_then(|member| member.department_id);
            json!({
                "employee": employee,
                "level": level,
                "department_id": department_id,
                "effective_capabilities": effective,
                "overrides": overrides.into_iter().map(|entry| json!({
                    "capability": entry.capability,
                    "effect": match entry.effect {
                        OverrideEffect::Grant => "grant",
                        OverrideEffect::Revoke => "revoke",
                    }
                })).collect::<Vec<_>>(),
            })
        }
        "set_level" => {
            let employee = required_field(&args.employee, "employee")?;
            let level = args
                .level
                .ok_or_else(|| invalid("level must be a positive integer"))?;
            set_employee_level(&mut ctx.permissions, &ctx.org, &ctx.actor, employee, level)
                .map_err(tool_error)?;
            json!({"employee": employee, "level": level, "status": "updated"})
        }
        "grant" | "revoke" => {
            let employee = required_field(&args.employee, "employee")?;
            let capability = required_field(&args.capability, "capability")?;
            let effect = if action == "grant" {
                OverrideEffect::Grant
            } else {
                OverrideEffect::Revoke
            };
            set_override(
                &mut ctx.permissions,
                &ctx.org,
                &ctx.actor,
                employee,
                capability,
                effect,
            )
            .map_err(tool_error)?;
            json!({"employee": employee, "capability": capability, "effect": action, "status": "updated"})
        }
        "clear_override" => {
            let employee = required_field(&args.employee, "employee")?;
            let capability = required_field(&args.capability, "capability")?;
            clear_override(
                &mut ctx.permissions,
                &ctx.org,
                &ctx.actor,
                employee,
                capability,
            )
            .map_err(tool_error)?;
            json!({"employee": employee, "capability": capability, "status": "cleared"})
        }
        "department" => {
            let department_id = args
                .department_id
                .ok_or_else(|| invalid("department_id must be an integer"))?;
            if ctx.org.department(department_id).is_none() {
                return Err(invalid(&format!("找不到部门 {department_id}")));
            }
            let overrides = ctx
                .permissions
                .department_overrides(department_id)
                .map_err(tool_error)?;
            let members = ctx.org.department_member_ids(department_id);
            json!({
                "department_id": department_id,
                "overrides": overrides.into_iter().map(|entry| json!({
                    "capability": entry.capability,
                    "effect": match entry.effect {
                        OverrideEffect::Grant => "grant",
                        OverrideEffect::Revoke => "revoke",
                    }
                })).collect::<Vec<_>>(),
                "member_count": members.len(),
                "members": members,
            })
        }
        "grant_to_department" | "revoke_from_department" => {
            let department_id = args
                .department_id
                .ok_or_else(|| invalid("department_id must be an integer"))?;
            let capability = required_field(&args.capability, "capability")?;
            let effect = if action == "grant_to_department" {
                OverrideEffect::Grant
            } else {
                OverrideEffect::Revoke
            };
            policy_set_department_override(
                &mut ctx.permissions,
                &ctx.org,
                &ctx.actor,
                department_id,
                capability,
                effect,
            )
            .map_err(tool_error)?;
            json!({
                "department_id": department_id,
                "capability": capability,
                "effect": if effect == OverrideEffect::Grant { "grant" } else { "revoke" },
                "status": "updated"
            })
        }
        "clear_department_override" => {
            let department_id = args
                .department_id
                .ok_or_else(|| invalid("department_id must be an integer"))?;
            let capability = required_field(&args.capability, "capability")?;
            policy_clear_department_override(
                &mut ctx.permissions,
                &ctx.org,
                &ctx.actor,
                department_id,
                capability,
            )
            .map_err(tool_error)?;
            json!({
                "department_id": department_id,
                "capability": capability,
                "status": "cleared"
            })
        }
        "set_supervisor" => {
            let department_id = args
                .department_id
                .ok_or_else(|| invalid("department_id must be an integer"))?;
            let supervisor = args
                .supervisor
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            validate_department_supervisor(
                &ctx.permissions,
                &ctx.org,
                &ctx.actor,
                department_id,
                supervisor,
            )
            .map_err(tool_error)?;
            let company = pg_employee::directory::compat::DirectoryCompany::open_at(
                &ctx.workspace.config_root,
            )
            .map_err(|error| {
                tool_error(AppError::new(
                    pg_error::ErrorCode::StorageIoError,
                    format!("无法打开公司目录：{error}"),
                ))
            })?;
            company
                .set_department_supervisor(department_id, supervisor)
                .map_err(|error| {
                    tool_error(AppError::new(
                        pg_error::ErrorCode::CommandRejected,
                        format!("无法更新部门总管：{error}"),
                    ))
                })?;
            let snapshot = company.directory().snapshot().map_err(|error| {
                tool_error(AppError::new(
                    pg_error::ErrorCode::StorageIoError,
                    error.to_string(),
                ))
            })?;
            ctx.org = OrganizationPolicy::from_snapshot(&snapshot);
            json!({"department_id": department_id, "supervisor": supervisor, "status": "updated"})
        }
        "audit" => {
            let limit = match args.limit {
                None => 50,
                Some(value) if (1..=500).contains(&value) => value as usize,
                Some(_) => return Err(invalid("limit must be between 1 and 500")),
            };
            let entries = ctx.permissions.audit(limit).map_err(tool_error)?;
            json!({
                "entries": entries.into_iter().map(|entry| json!({
                    "id": entry.id,
                    "actor": entry.actor,
                    "target": entry.target,
                    "action": entry.action,
                    "capability": entry.capability,
                    "detail": entry.detail,
                    "created_at": entry.created_at,
                })).collect::<Vec<_>>()
            })
        }
        _ => {
            return Err(invalid(
                "unsupported action; valid actions: list_levels, employee, set_level, grant, revoke, clear_override, department, grant_to_department, revoke_from_department, clear_department_override, set_supervisor, audit",
            ));
        }
    };
    Ok(result)
}

fn required_field<'a>(value: &'a Option<String>, name: &str) -> AgentResult<&'a str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{name} must be a non-empty string")))
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::{OrgDepartment, OrgMember, PermissionAccess};
    use crate::company_workbench::permissions::{
        LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE,
    };
    use pg_agent_core::CancellationToken;
    use pg_tool_runtime::{ToolRegistry, ToolRestriction};

    fn org() -> OrganizationPolicy {
        OrganizationPolicy::new()
            .with_departments([OrgDepartment {
                id: 1,
                parent_id: None,
            }])
            .with_members([
                OrgMember {
                    id: "GH-0001".into(),
                    manager_id: None,
                    department_id: None,
                },
                OrgMember {
                    id: "GH-0002".into(),
                    manager_id: Some("GH-0001".into()),
                    department_id: Some(1),
                },
                OrgMember {
                    id: "GH-0003".into(),
                    manager_id: Some("GH-0002".into()),
                    department_id: Some(1),
                },
            ])
            .with_supervisors([(1, "GH-0002".to_owned())])
    }

    fn setup() -> (
        ToolRegistry<CompanyPermissionContext, PermissionAccess>,
        OrganizationPolicy,
        CompanyPermissions,
    ) {
        let mut permissions = CompanyPermissions::in_memory().unwrap();
        let org = org();
        set_employee_level(&mut permissions, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap();
        set_employee_level(
            &mut permissions,
            &org,
            "operator",
            "GH-0002",
            LEVEL_DEPARTMENT_HEAD,
        )
        .unwrap();
        set_employee_level(
            &mut permissions,
            &org,
            "operator",
            "GH-0003",
            LEVEL_EMPLOYEE,
        )
        .unwrap();
        let mut registry = ToolRegistry::<CompanyPermissionContext, PermissionAccess>::new()
            .with_authorizer(|_, _, _| true)
            .with_capability_gate(|access, capability| access.allows(capability));
        assert!(registry.register(CompanyPermissionTool));
        (registry, org, permissions)
    }

    fn access(permissions: &CompanyPermissions, employee: &str) -> PermissionAccess {
        PermissionAccess::for_employee(permissions, employee).unwrap()
    }

    fn call(
        registry: &ToolRegistry<CompanyPermissionContext, PermissionAccess>,
        access: &PermissionAccess,
        ctx: &mut CompanyPermissionContext,
        arguments: Value,
    ) -> AgentResult<String> {
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        registry.execute(access, NAME, ctx, &call, &arguments)
    }

    #[test]
    fn boss_and_department_head_can_use_tool_but_employee_cannot_discover_it() {
        let (registry, org, permissions) = setup();
        let boss = access(&permissions, "GH-0001");
        let head = access(&permissions, "GH-0002");
        let employee = access(&permissions, "GH-0003");
        assert!(
            registry
                .discover_in(&employee, None, &ToolRestriction::default())
                .is_empty()
        );
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0002".into(),
            permissions,
            org,
            workspace: CompanyWorkspace::default(),
            session_events: None,
        };
        let output = call(
            &registry,
            &head,
            &mut ctx,
            json!({"action": "grant", "employee": "GH-0003", "capability": "company.task.assign"}),
        );
        assert!(output.is_ok(), "{output:?}");
        ctx.actor = "GH-0001".into();
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({"action": "set_level", "employee": "GH-0003", "level": 2}),
        );
        assert!(output.is_ok(), "{output:?}");
        ctx.actor = "GH-0002".into();
        let output = call(
            &registry,
            &head,
            &mut ctx,
            json!({"action": "set_level", "employee": "GH-0003", "level": 2}),
        );
        assert!(output.is_err());
        let output = call(
            &registry,
            &employee,
            &mut ctx,
            json!({"action": "list_levels"}),
        );
        assert!(output.is_err());
    }

    #[test]
    fn list_levels_and_employee_queries_return_structured_json() {
        let (registry, org, permissions) = setup();
        let boss = access(&permissions, "GH-0001");
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org,
            workspace: CompanyWorkspace::default(),
            session_events: None,
        };
        let output = call(&registry, &boss, &mut ctx, json!({"action": "list_levels"})).unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["levels"].as_array().unwrap().len(), 3);
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({"action": "employee", "employee": "GH-0002"}),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert!(
            value["effective_capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|cap| cap == "company.task.assign")
        );
    }

    #[test]
    fn department_override_actions_grant_query_and_clear() {
        let (registry, org, permissions) = setup();
        let boss = access(&permissions, "GH-0001");
        let head = access(&permissions, "GH-0002");
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org,
            workspace: CompanyWorkspace::default(),
            session_events: None,
        };
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({
                "action": "grant_to_department",
                "department_id": 1,
                "capability": "developer.shell"
            }),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["effect"], "grant");
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({"action": "employee", "employee": "GH-0003"}),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["department_id"], 1);
        assert!(
            value["effective_capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|cap| cap == "developer.shell")
        );
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({"action": "department", "department_id": 1}),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["overrides"].as_array().unwrap().len(), 1);
        assert_eq!(value["member_count"], 2);
        ctx.actor = "GH-0002".into();
        assert!(
            call(
                &registry,
                &head,
                &mut ctx,
                json!({
                    "action": "grant_to_department",
                    "department_id": 1,
                    "capability": "developer.shell"
                }),
            )
            .is_err()
        );
        ctx.actor = "GH-0001".into();
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({
                "action": "clear_department_override",
                "department_id": 1,
                "capability": "developer.shell"
            }),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["status"], "cleared");
        let output = call(
            &registry,
            &boss,
            &mut ctx,
            json!({"action": "employee", "employee": "GH-0003"}),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert!(
            !value["effective_capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|cap| cap == "developer.shell")
        );
    }
}
