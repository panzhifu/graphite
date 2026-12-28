//! Native `company.permission` tool backed by the company permission store
//! and hierarchy policy. This is the first company tool wired through the
//! unified tool runtime.

use pg_agent_core::{AgentError, AgentResult, SessionEvent, ToolRisk, ToolSpec};
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Value, json};

use super::permission_policy::{
    OrganizationPolicy, clear_override, set_employee_level, set_override,
    validate_department_supervisor,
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
    /// 0 for interactive employee chat; each background delivery increments it.
    pub message_depth: u8,
    /// Optional sink for log-only session events emitted by tools (e.g.
    /// sandbox mode switches) that the host appends to its Session.
    pub session_events: Option<std::sync::Arc<std::sync::Mutex<Vec<SessionEvent>>>>,
}

pub struct CompanyPermissionTool;

impl Tool<CompanyPermissionContext> for CompanyPermissionTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Manage company permission levels, capability grants/revocations, department supervisors and audit records. Requires company.permission.grant_department or higher."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list_levels", "employee", "set_level", "grant", "revoke", "clear_override", "set_supervisor", "audit"]
                    },
                    "employee": {"type": "string", "description": "Employee id (GH-xxxx)."},
                    "level": {"type": "integer", "minimum": 1},
                    "capability": {"type": "string", "description": "Capability atom such as company.task.assign."},
                    "department_id": {"type": "integer", "minimum": 1},
                    "supervisor": {"type": ["string", "null"], "description": "Department supervisor employee id, or null to clear."},
                    "limit": {"type": "integer", "minimum": 1}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            risk: ToolRisk::Write,
        }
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
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        execute(ctx, arguments)
    }
}

fn execute(ctx: &mut CompanyPermissionContext, arguments: &Value) -> AgentResult<String> {
    let object = arguments
        .as_object()
        .ok_or_else(|| invalid("arguments must be an object"))?;
    let action = required_str(object, "action")?;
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
            let employee = required_str(object, "employee")?;
            let level = ctx
                .permissions
                .employee_level(employee)
                .map_err(tool_error)?;
            let effective = ctx
                .permissions
                .effective_capabilities(employee)
                .map_err(tool_error)?;
            let overrides = ctx.permissions.overrides(employee).map_err(tool_error)?;
            json!({
                "employee": employee,
                "level": level,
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
            let employee = required_str(object, "employee")?;
            let level = required_u32(object, "level")?;
            set_employee_level(&mut ctx.permissions, &ctx.org, &ctx.actor, employee, level)
                .map_err(tool_error)?;
            json!({"employee": employee, "level": level, "status": "updated"})
        }
        "grant" | "revoke" => {
            let employee = required_str(object, "employee")?;
            let capability = required_str(object, "capability")?;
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
            let employee = required_str(object, "employee")?;
            let capability = required_str(object, "capability")?;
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
        "set_supervisor" => {
            let department_id = required_i64(object, "department_id")?;
            let supervisor = match object.get("supervisor") {
                None => None,
                Some(Value::Null) => None,
                Some(Value::String(value)) if !value.trim().is_empty() => Some(value.as_str()),
                Some(_) => return Err(invalid("supervisor must be an employee id or null")),
            };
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
            let limit = match object.get("limit") {
                None => 50,
                Some(value) => value
                    .as_u64()
                    .filter(|value| (1..=500).contains(value))
                    .ok_or_else(|| invalid("limit must be between 1 and 500"))?
                    as usize,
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
        _ => return Err(invalid("unsupported action")),
    };
    serde_json::to_string(&result).map_err(|error| invalid(&format!("serialize result: {error}")))
}

fn required_str<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn required_u32(object: &serde_json::Map<String, Value>, key: &str) -> AgentResult<u32> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| invalid(&format!("{key} must be a positive integer")))
}

fn required_i64(object: &serde_json::Map<String, Value>, key: &str) -> AgentResult<i64> {
    object
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| invalid(&format!("{key} must be an integer")))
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
    use crate::company_workbench::permission_policy::{
        OrgDepartment, OrgMember, PermissionAccess, set_department_supervisor,
    };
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
        set_department_supervisor(&mut permissions, &org, "operator", 1, Some("GH-0002")).unwrap();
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
            message_depth: 0,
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
            message_depth: 0,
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
}
