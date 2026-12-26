//! Company-level unified tool registry and agent profiles.
//!
//! One runtime registry holds all company tools. Profiles only narrow the
//! visible and executable set; effective capability checks stay live through
//! `PermissionAccess` and the runtime capability gate.

use std::path::Path;
use std::sync::{Arc, Mutex};

use pg_agent_core::{
    AgentError, AgentResult, CancellationToken, ToolDispatcher, ToolInvocation, ToolRisk, ToolSpec,
};
use pg_tool_api::ToolCapability;
use pg_tool_runtime::{ResolvedToolSet, ToolCall, ToolRegistry, ToolRestriction};
use serde_json::Value;

use crate::workspace::agent::developer_tool::DeveloperPiTool;
use crate::workspace::agent::worktree_tool::WorktreeTool;

use super::document_tool::DocumentTool;
use super::member_tool::MemberTool;
use super::memory_tool::MemoryTool;
use super::permission_policy::{OrganizationPolicy, PermissionAccess};
use super::permission_tool::{CompanyPermissionContext, CompanyPermissionTool};
use super::permissions::{CompanyPermissions, DEFAULT_LEVEL, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD};
use super::project_tool::ProjectTool;
use super::task_tool::TaskTool;
use pg_employee::directory::EmployeeDirectory;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompanyProfile {
    Boss,
    DepartmentHead,
    Employee,
    WorkspaceAgent,
}

impl CompanyProfile {
    pub const ALL: [Self; 4] = [
        Self::Boss,
        Self::DepartmentHead,
        Self::Employee,
        Self::WorkspaceAgent,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Boss => "boss",
            Self::DepartmentHead => "department_head",
            Self::Employee => "employee",
            Self::WorkspaceAgent => "workspace_agent",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "boss" => Some(Self::Boss),
            "department_head" => Some(Self::DepartmentHead),
            "employee" => Some(Self::Employee),
            "workspace_agent" => Some(Self::WorkspaceAgent),
            _ => None,
        }
    }

    /// Profile-level capability policy. This is an additional ceiling above
    /// the employee capability set; it never grants capabilities by itself.
    pub fn allows_capability(self, capability: &str) -> bool {
        if is_subagent_tool(capability) || capability.starts_with("agent.collaboration") {
            return false;
        }
        match self {
            Self::Boss => true,
            Self::DepartmentHead => capability.starts_with("company."),
            Self::Employee => {
                capability.starts_with("company.") && !capability.starts_with("company.permission.")
            }
            Self::WorkspaceAgent => {
                capability.starts_with("canvas.")
                    || capability.starts_with("plugin.")
                    || capability.starts_with("workflow.")
                    || capability.starts_with("developer.")
            }
        }
    }

    pub fn allows_tool(self, name: &str, capability: Option<&ToolCapability>) -> bool {
        if is_subagent_tool(name) {
            return false;
        }
        match capability {
            Some(capability) => self.allows_capability(capability.as_str()),
            None => self.allows_capability(name),
        }
    }
}

fn refreshed_access(access: &PermissionAccess, store: &CompanyPermissions) -> PermissionAccess {
    if access.is_operator {
        return PermissionAccess::operator();
    }
    PermissionAccess::for_employee(store, &access.principal).unwrap_or_else(|_| PermissionAccess {
        principal: access.principal.clone(),
        is_operator: false,
        capabilities: Default::default(),
    })
}

fn is_subagent_tool(name: &str) -> bool {
    matches!(
        name,
        "spawn_agent" | "list_agents" | "send_message" | "wait_agent" | "interrupt_agent"
    )
}

/// Company tool registry backed by the single generic runtime registry.
pub struct CompanyToolRegistry {
    runtime: ToolRegistry<CompanyPermissionContext, PermissionAccess>,
}

impl Default for CompanyToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyToolRegistry {
    pub fn new() -> Self {
        let mut runtime = ToolRegistry::<CompanyPermissionContext, PermissionAccess>::new()
            .with_authorizer(|_, _, _| true)
            .with_capability_gate(|access, capability| access.allows(capability));
        let _ = runtime.register(CompanyPermissionTool);
        for tool in DocumentTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in MemberTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in MemoryTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in ProjectTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in TaskTool::all() {
            let _ = runtime.register(tool);
        }
        let _ = runtime.register(DeveloperPiTool::new());
        let _ = runtime.register(WorktreeTool::new());
        Self { runtime }
    }

    pub fn runtime(&self) -> &ToolRegistry<CompanyPermissionContext, PermissionAccess> {
        &self.runtime
    }

    pub fn restriction(&self, profile: CompanyProfile) -> ToolRestriction {
        let allow = self
            .runtime
            .specs()
            .into_iter()
            .filter(|spec| {
                let capability = self.runtime.capability(&spec.name);
                profile.allows_tool(&spec.name, capability.as_ref())
            })
            .map(|spec| spec.name)
            .collect::<Vec<_>>();
        ToolRestriction::allow(allow)
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.runtime.specs()
    }

    pub fn discover(&self, profile: CompanyProfile, access: &PermissionAccess) -> Vec<ToolSpec> {
        let restriction = self.restriction(profile);
        self.runtime.discover_restricted(access, &restriction)
    }

    pub fn resolve(&self, profile: CompanyProfile, access: &PermissionAccess) -> ResolvedToolSet {
        let restriction = self.restriction(profile);
        self.runtime.resolve(access, &restriction)
    }

    pub fn allows(
        &self,
        profile: CompanyProfile,
        access: &PermissionAccess,
        name: &str,
        arguments: &Value,
    ) -> bool {
        let restriction = self.restriction(profile);
        self.runtime
            .allows_restricted(access, &restriction, name, arguments)
    }

    pub fn execute(
        &self,
        profile: CompanyProfile,
        access: &PermissionAccess,
        name: &str,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if !access.is_operator && access.principal != ctx.actor {
            return Err(AgentError::ToolFailed {
                name: name.into(),
                message: "tool identity does not match call context".into(),
            });
        }
        let restriction = self.restriction(profile);
        let live = refreshed_access(access, &ctx.permissions);
        self.runtime
            .execute_restricted(&live, &restriction, name, ctx, call, arguments)
    }

    pub fn dispatcher(
        self: &Arc<Self>,
        profile: CompanyProfile,
        access: PermissionAccess,
        ctx: CompanyPermissionContext,
    ) -> CompanyDispatcher {
        let resolved = self.resolve(profile, &access);
        CompanyDispatcher {
            registry: self.clone(),
            profile,
            access,
            resolved,
            ctx: Mutex::new(ctx),
        }
    }
}

/// Runtime bundle for one employee agent conversation.
pub struct CompanyRuntime {
    pub profile: CompanyProfile,
    pub access: PermissionAccess,
    pub context: CompanyPermissionContext,
    pub registry: Arc<CompanyToolRegistry>,
    pub level: u32,
}

impl CompanyRuntime {
    /// Open the company database and overview snapshot for `employee_id`.
    /// The boss (GH-0001) is bootstrapped to L3 when no explicit level exists
    /// yet, matching "总智能体默认拥有公司全部能力".
    pub fn open_at(config_root: &Path, employee_id: &str) -> Result<Self, String> {
        let data_dir = config_root.join("agent-company");
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| format!("无法创建公司数据目录：{error}"))?;
        let mut permissions = CompanyPermissions::open(&data_dir.join("agent_company.db"))
            .map_err(|error| format!("无法打开公司权限库：{error}"))?;
        if employee_id == "GH-0001"
            && permissions
                .employee_level(employee_id)
                .map_err(|error| error.to_string())?
                .is_none()
        {
            permissions
                .set_employee_level("operator", employee_id, LEVEL_BOSS)
                .map_err(|error| error.to_string())?;
        }
        let directory = EmployeeDirectory::open_at(config_root)
            .map_err(|error| format!("无法打开员工总览：{error}"))?;
        let snapshot = directory
            .snapshot()
            .map_err(|error| format!("无法读取员工总览：{error}"))?;
        if let Ok(id) = graphite_company_model::EmployeeId::parse(employee_id)
            && let Some(node) = snapshot.employee(&id)
            && !pg_employee::directory::is_canvas_visible(node.profile.status)
        {
            return Err(format!("员工 {employee_id} 已离职或不在任"));
        }
        let org = OrganizationPolicy::from_snapshot(&snapshot);
        let level = permissions
            .employee_level(employee_id)
            .map_err(|error| error.to_string())?
            .unwrap_or(DEFAULT_LEVEL);
        let profile = match level {
            level if level >= LEVEL_BOSS => CompanyProfile::Boss,
            level if level >= LEVEL_DEPARTMENT_HEAD => CompanyProfile::DepartmentHead,
            _ => CompanyProfile::Employee,
        };
        let access = PermissionAccess::for_employee(&permissions, employee_id)
            .map_err(|error| error.to_string())?;
        let context = CompanyPermissionContext {
            actor: employee_id.to_owned(),
            permissions,
            org,
            workspace: super::workspace_store::CompanyWorkspace::new(config_root),
        };
        let registry = Arc::new(CompanyToolRegistry::new());
        Ok(Self {
            profile,
            access,
            context,
            registry,
            level,
        })
    }

    pub fn into_dispatcher(self) -> CompanyDispatcher {
        self.registry
            .dispatcher(self.profile, self.access, self.context)
    }
}

/// Owned `ToolDispatcher` adapter for one company agent conversation/step.
pub struct CompanyDispatcher {
    registry: Arc<CompanyToolRegistry>,
    profile: CompanyProfile,
    access: PermissionAccess,
    resolved: ResolvedToolSet,
    ctx: Mutex<CompanyPermissionContext>,
}

impl CompanyDispatcher {
    pub fn profile(&self) -> CompanyProfile {
        self.profile
    }

    pub fn resolved(&self) -> &ResolvedToolSet {
        &self.resolved
    }

    fn execute_call(
        &self,
        name: &str,
        arguments: &Value,
        call: &ToolCall<'_>,
    ) -> AgentResult<String> {
        let mut ctx = self.ctx.lock().map_err(|_| AgentError::ToolFailed {
            name: name.into(),
            message: "company tool context unavailable".into(),
        })?;
        let live = refreshed_access(&self.access, &ctx.permissions);
        self.registry.runtime.execute_resolved(
            &live,
            &self.resolved,
            name,
            &mut ctx,
            call,
            arguments,
        )
    }
}

impl ToolDispatcher for CompanyDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        self.resolved.specs().to_vec()
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.resolved
            .specs()
            .iter()
            .find(|spec| spec.name == name)
            .map(|spec| spec.risk)
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        if !self.resolved.contains(name) {
            return false;
        }
        let Ok(ctx) = self.ctx.lock() else {
            return false;
        };
        let live = refreshed_access(&self.access, &ctx.permissions);
        self.registry.allows(self.profile, &live, name, arguments)
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        let token = CancellationToken::default();
        let call = ToolCall::new("", "", &token);
        self.execute_call(name, arguments, &call)
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        let tool_call = ToolCall::new(
            call.session_id.as_str(),
            call.call_id.as_str(),
            call.cancellation,
        )
        .with_invocation(call);
        self.execute_call(call.name, call.arguments, &tool_call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::{
        OrgDepartment, OrgMember, OrganizationPolicy, set_department_supervisor, set_employee_level,
    };
    use crate::company_workbench::permissions::{
        CompanyPermissions, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE,
    };
    use serde_json::json;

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
        Arc<CompanyToolRegistry>,
        CompanyPermissions,
        OrganizationPolicy,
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
        (Arc::new(CompanyToolRegistry::new()), permissions, org)
    }

    fn access(permissions: &CompanyPermissions, employee: &str) -> PermissionAccess {
        PermissionAccess::for_employee(permissions, employee).unwrap()
    }

    #[test]
    fn profiles_filter_tools_and_capabilities() {
        let (registry, permissions, _org) = setup();
        let boss = access(&permissions, "GH-0001");
        let head = access(&permissions, "GH-0002");
        let employee = access(&permissions, "GH-0003");
        let boss_names: Vec<_> = registry
            .discover(CompanyProfile::Boss, &boss)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(boss_names.iter().any(|name| name == "company.permission"));
        assert!(boss_names.iter().any(|name| name == "developer.pi"));
        assert!(boss_names.iter().any(|name| name == "developer.worktree"));
        let head_names: Vec<_> = registry
            .discover(CompanyProfile::DepartmentHead, &head)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(head_names.iter().any(|name| name == "company.permission"));
        assert!(head_names.iter().any(|name| name == "company.task.create"));
        assert!(
            head_names
                .iter()
                .any(|name| name == "company.document.delete")
        );
        assert!(!head_names.iter().any(|name| name == "developer.pi"));
        let employee_names: Vec<_> = registry
            .discover(CompanyProfile::Employee, &employee)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(
            employee_names
                .iter()
                .any(|name| name == "company.task.query")
        );
        assert!(
            employee_names
                .iter()
                .any(|name| name == "company.document.query")
        );
        assert!(
            employee_names
                .iter()
                .any(|name| name == "company.document.update")
        );
        assert!(
            !employee_names
                .iter()
                .any(|name| name == "company.task.create")
        );
        assert!(
            !employee_names
                .iter()
                .any(|name| name == "company.document.delete")
        );
        assert!(
            !employee_names
                .iter()
                .any(|name| name == "company.permission")
        );
        // Profile ceiling prevents an employee override from exposing permission tools.
        let mut elevated = employee.clone();
        elevated
            .capabilities
            .insert(ToolCapability::parse("company.permission.grant_department").unwrap());
        assert!(
            !registry
                .discover(CompanyProfile::Employee, &elevated)
                .iter()
                .any(|s| s.name == "company.permission")
        );
        let operator = PermissionAccess::operator();
        let workspace = registry.discover(CompanyProfile::WorkspaceAgent, &operator);
        assert!(workspace.iter().any(|s| s.name == "developer.pi"));
        assert!(!workspace.iter().any(|s| s.name == "company.permission"));
        for profile in CompanyProfile::ALL {
            for spec in registry.discover(profile, &boss) {
                assert!(!is_subagent_tool(&spec.name));
            }
        }
    }

    #[test]
    fn dispatcher_executes_permission_tool_as_boss_and_rejects_mismatched_actor() {
        let (registry, permissions, org) = setup();
        let boss = access(&permissions, "GH-0001");
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org,
            workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        };
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let output = registry
            .execute(
                CompanyProfile::Boss,
                &boss,
                "company.permission",
                &mut ctx,
                &call,
                &json!({"action":"set_level","employee":"GH-0003","level":2}),
            )
            .unwrap();
        assert!(output.contains("updated"));
        let employee_bad = access(&ctx.permissions, "GH-0003");
        let mismatch = registry.execute(
            CompanyProfile::Boss,
            &employee_bad,
            "company.permission",
            &mut ctx,
            &call,
            &json!({"action":"list_levels"}),
        );
        assert!(mismatch.is_err());
        let dispatcher = registry.dispatcher(CompanyProfile::Boss, boss.clone(), ctx);
        assert!(
            dispatcher
                .specs()
                .iter()
                .any(|s| s.name == "company.permission")
        );
        assert!(dispatcher.allows("company.permission", &json!({"action":"list_levels"})));
        assert!(!dispatcher.allows("unknown.tool", &json!({})));
    }

    #[test]
    fn runtime_bootstraps_boss_and_selects_profile_by_level() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
        assert_eq!(runtime.profile, CompanyProfile::Boss);
        assert_eq!(runtime.level, LEVEL_BOSS);
        assert!(
            runtime
                .access
                .allows(&ToolCapability::parse("company.permission.grant_department").unwrap())
        );
        let dispatcher = runtime.into_dispatcher();
        assert!(
            dispatcher
                .specs()
                .iter()
                .any(|s| s.name == "company.permission")
        );

        let employee = CompanyRuntime::open_at(dir.path(), "GH-0099").unwrap();
        assert_eq!(employee.profile, CompanyProfile::Employee);
        assert_eq!(employee.level, LEVEL_EMPLOYEE);
        let employee_specs = employee
            .registry
            .discover(employee.profile, &employee.access);
        assert!(
            employee_specs
                .iter()
                .any(|s| s.name == "company.task.query")
        );
        assert!(
            employee_specs
                .iter()
                .any(|s| s.name == "company.document.query")
        );
        assert!(
            !employee_specs
                .iter()
                .any(|s| s.name == "company.permission")
        );
        assert!(!employee_specs.iter().any(|s| s.name == "developer.pi"));
    }

    #[test]
    fn agent_loop_runs_boss_permission_tool_and_denies_employee_tool_calls() {
        use pg_agent_core::{
            AgentLoop, MockModelAdapter, ModelResponse, PermissionMode, Session, SessionEvent,
            SessionId,
        };

        let dir = tempfile::tempdir().unwrap();
        let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
        let adapter = MockModelAdapter::new();
        adapter.push_response(ModelResponse::tool_call(
            "company.permission",
            json!({"action":"list_levels"}),
        ));
        adapter.push_response(ModelResponse::text("完成"));
        let agent = AgentLoop::new(Box::new(adapter), runtime.into_dispatcher(), 4)
            .with_permission(PermissionMode::Trust);
        let mut session = Session::new(SessionId::generate());
        agent.run_turn(&mut session, "查看权限等级").unwrap();
        assert!(session.events().any(|event| matches!(
            event,
            SessionEvent::ToolResult { name, ok: true, output, .. }
                if name == "company.permission" && output.contains("levels")
        )));

        let employee = CompanyRuntime::open_at(dir.path(), "GH-0099").unwrap();
        let adapter = MockModelAdapter::new();
        adapter.push_response(ModelResponse::tool_call(
            "company.permission",
            json!({"action":"list_levels"}),
        ));
        adapter.push_response(ModelResponse::text("完成"));
        let agent = AgentLoop::new(Box::new(adapter), employee.into_dispatcher(), 4)
            .with_permission(PermissionMode::Trust);
        let mut session = Session::new(SessionId::generate());
        let _ = agent.run_turn(&mut session, "尝试提权");
        let result = session.events().find_map(|event| match event {
            SessionEvent::ToolResult {
                name, ok, output, ..
            } if name == "company.permission" => Some((*ok, output.clone())),
            _ => None,
        });
        // The tool is not in the employee's tool specs; AgentLoop returns a
        // structured denial and the model can continue.
        if let Some((ok, output)) = result {
            assert!(
                !ok,
                "employee must not execute company.permission: {output}"
            );
        }
    }

    #[test]
    fn execution_rechecks_live_capabilities_after_revocation() {
        let (registry, permissions, org) = setup();
        let boss = access(&permissions, "GH-0001");
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org,
            workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        };
        ctx.permissions
            .set_override(
                "operator",
                "GH-0001",
                "company.permission.grant_department",
                crate::company_workbench::permissions::OverrideEffect::Revoke,
            )
            .unwrap();
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let result = registry.execute(
            CompanyProfile::Boss,
            &boss,
            "company.permission",
            &mut ctx,
            &call,
            &json!({"action":"list_levels"}),
        );
        assert!(
            result.is_err(),
            "stale access snapshot must not authorize execution"
        );
    }

    #[test]
    fn employee_capabilities_enable_reads_and_own_updates_but_not_task_create_or_doc_delete() {
        let (registry, permissions, _org) = setup();
        let employee = access(&permissions, "GH-0003");
        assert!(registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.task.query",
            &json!({})
        ));
        assert!(registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.task.update",
            &json!({})
        ));
        assert!(registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.document.query",
            &json!({})
        ));
        assert!(registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.document.update",
            &json!({})
        ));
        assert!(!registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.task.create",
            &json!({})
        ));
        assert!(!registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.task.assign",
            &json!({})
        ));
        assert!(!registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.task.review",
            &json!({})
        ));
        assert!(!registry.allows(
            CompanyProfile::Employee,
            &employee,
            "company.document.delete",
            &json!({})
        ));
        let head = access(&permissions, "GH-0002");
        assert!(registry.allows(
            CompanyProfile::DepartmentHead,
            &head,
            "company.task.create",
            &json!({})
        ));
        assert!(registry.allows(
            CompanyProfile::DepartmentHead,
            &head,
            "company.task.review",
            &json!({})
        ));
        assert!(registry.allows(
            CompanyProfile::DepartmentHead,
            &head,
            "company.document.delete",
            &json!({})
        ));
    }

    #[test]
    fn workspace_agent_resolves_developer_tools_with_operator_access() {
        let (registry, _permissions, _org) = setup();
        let operator = PermissionAccess::operator();
        let resolved = registry.resolve(CompanyProfile::WorkspaceAgent, &operator);
        assert!(resolved.contains("developer.pi"));
        assert!(!resolved.contains("company.permission"));
    }
}
