//! Company-level unified tool registry and agent profiles.
//!
//! One runtime registry holds all company tools. Profiles only narrow the
//! visible and executable set; effective capability checks stay live through
//! `PermissionAccess` and the runtime capability gate.

use std::path::Path;
use std::sync::Arc;

use pg_agent_core::{AgentError, AgentResult, McpToolBridge, ToolSpec};
use pg_model::PluginRegistry;
use pg_tool_api::{ToolCapability, ToolExposure};
use pg_tool_runtime::{ListToolsContext, ResolvedToolSet, ToolCall, ToolRegistry, ToolRestriction};
use serde_json::Value;

use super::skill_market_tool::SkillMarketTool;
use super::tool_meta::register_tool;
use super::tool_search::{is_subagent_tool, tool_search_spec};

use crate::workspace::agent::worktree_tool::WorktreeTool;

use super::asset_tool::AssetQueryTool;
use super::avatar_tool::AvatarTool;
use super::code_tool::CodeTool;
use super::department_tool::DepartmentTool;
use super::document_tool::DocumentTool;
use super::github_tool::{GithubQueryTool, GithubWriteTool};
use super::member_tool::MemberTool;
use super::memory_tool::MemoryTool;
use super::permission_policy::{OrganizationPolicy, PermissionAccess};
use super::permission_tool::{CompanyPermissionContext, CompanyPermissionTool};
use super::permissions::{CompanyPermissions, DEFAULT_LEVEL, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD};
use super::plugin_install_tool::PluginInstallTool;
use super::project_tool::ProjectTool;
use super::sandbox_tool::SandboxModeTool;
use super::shell_tool::{ShellJobTool, ShellTool};
use super::task_pr_tool::TaskPullRequestTool;
use super::task_tool::TaskTool;
use super::terminal_tool::TerminalTool;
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
            Self::DepartmentHead => {
                capability.starts_with("company.") || capability.starts_with("developer.")
            }
            Self::Employee => {
                (capability.starts_with("company.")
                    && !capability.starts_with("company.permission."))
                    || capability.starts_with("developer.")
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

pub(super) fn refreshed_access(
    access: &PermissionAccess,
    store: &CompanyPermissions,
) -> PermissionAccess {
    if access.is_operator {
        return PermissionAccess::operator();
    }
    PermissionAccess::for_employee(store, &access.principal).unwrap_or_else(|_| PermissionAccess {
        principal: access.principal.clone(),
        is_operator: false,
        capabilities: Default::default(),
    })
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
        Self::new_with_plugins(None)
    }

    pub fn with_plugins(config_root: &Path) -> Self {
        Self::new_with_plugins(super::plugin_runtime::load_registry(config_root))
    }

    pub fn with_plugins_and_mcp(config_root: &Path, bridge: Arc<McpToolBridge>) -> Self {
        Self::new_with_plugins_and_mcp(
            super::plugin_runtime::load_registry(config_root),
            Some(bridge),
        )
    }

    pub fn with_plugin_registry(plugins: Arc<PluginRegistry>) -> Self {
        Self::new_with_plugins(Some(plugins))
    }

    pub(crate) fn with_plugin_registry_and_mcp(
        plugins: Arc<PluginRegistry>,
        bridge: Arc<McpToolBridge>,
    ) -> Self {
        Self::new_with_plugins_and_mcp(Some(plugins), Some(bridge))
    }

    fn new_with_plugins(plugins: Option<Arc<PluginRegistry>>) -> Self {
        Self::new_with_plugins_and_mcp(plugins, None)
    }

    fn new_with_plugins_and_mcp(
        plugins: Option<Arc<PluginRegistry>>,
        bridge: Option<Arc<McpToolBridge>>,
    ) -> Self {
        let mut runtime = ToolRegistry::<CompanyPermissionContext, PermissionAccess>::new()
            .with_authorizer(|_, _, _| true)
            .with_capability_gate(|access, capability| access.allows(capability));
        register_tool(&mut runtime, CompanyPermissionTool);
        for tool in AvatarTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in CodeTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in DocumentTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in MemberTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in MemoryTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in super::message_tool::MessageTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in DepartmentTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in ProjectTool::all() {
            register_tool(&mut runtime, tool);
        }
        register_tool(&mut runtime, GithubQueryTool);
        register_tool(&mut runtime, GithubWriteTool);
        for tool in TaskTool::all() {
            register_tool(&mut runtime, tool);
        }
        register_tool(&mut runtime, TaskPullRequestTool);
        register_tool(&mut runtime, AssetQueryTool);
        register_tool(&mut runtime, super::skill_tool::SkillLoadTool);
        for tool in SkillMarketTool::all() {
            register_tool(&mut runtime, tool);
        }
        register_tool(&mut runtime, PluginInstallTool);
        register_tool(&mut runtime, ShellTool);
        for tool in ShellJobTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in TerminalTool::all() {
            register_tool(&mut runtime, tool);
        }
        for tool in SandboxModeTool::all() {
            register_tool(&mut runtime, tool);
        }
        register_tool(&mut runtime, WorktreeTool::new());
        if let Some(plugins) = plugins {
            for tool in super::plugin_runtime::PluginTool::all(plugins) {
                let _ = runtime.register(tool);
            }
        }
        if let Some(bridge) = bridge {
            for spec in bridge.specs() {
                let _ = runtime.register(super::mcp_runtime::McpTool::new(
                    bridge.clone(),
                    spec.clone(),
                ));
            }
        }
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

    pub fn list_context(profile: CompanyProfile, access: &PermissionAccess) -> ListToolsContext {
        ListToolsContext::new()
            .with_actor(access.principal.clone())
            .with_profile(profile.name())
    }

    pub fn discover(&self, profile: CompanyProfile, access: &PermissionAccess) -> Vec<ToolSpec> {
        let context = Self::list_context(profile, access);
        self.discover_with_context(profile, access, &context)
    }

    pub fn discover_with_context(
        &self,
        profile: CompanyProfile,
        access: &PermissionAccess,
        context: &ListToolsContext,
    ) -> Vec<ToolSpec> {
        let restriction = self.restriction(profile);
        let all = self
            .runtime
            .discover_with_context(access, &restriction, context);
        let has_deferred = all
            .iter()
            .any(|spec| spec.exposure() == ToolExposure::Deferred);
        let mut specs: Vec<ToolSpec> = all
            .into_iter()
            .filter(|spec| spec.exposure() == ToolExposure::Direct)
            .collect();
        if has_deferred {
            specs.push(tool_search_spec());
        }
        specs
    }

    pub fn resolve(&self, profile: CompanyProfile, access: &PermissionAccess) -> ResolvedToolSet {
        let context = Self::list_context(profile, access);
        self.resolve_with_context(profile, access, &context)
    }

    pub fn resolve_with_context(
        &self,
        profile: CompanyProfile,
        access: &PermissionAccess,
        context: &ListToolsContext,
    ) -> ResolvedToolSet {
        let restriction = self.restriction(profile);
        self.runtime
            .resolve_with_context(access, &restriction, context)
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
        self.dispatcher_with_loaded(profile, access, ctx, Vec::new())
    }

    pub fn dispatcher_with_loaded(
        self: &Arc<Self>,
        profile: CompanyProfile,
        access: PermissionAccess,
        ctx: CompanyPermissionContext,
        loaded: Vec<String>,
    ) -> CompanyDispatcher {
        let context = Self::list_context(profile, &access);
        let resolved = self.resolve_with_context(profile, &access, &context);
        CompanyDispatcher::new(self.clone(), profile, access, resolved, ctx, loaded)
    }

    pub(super) fn execute_resolved(
        &self,
        access: &PermissionAccess,
        resolved: &ResolvedToolSet,
        name: &str,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        self.runtime
            .execute_resolved(access, resolved, name, ctx, call, arguments)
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

pub use super::permissions::DEFAULT_BOSS_ID;

/// Bootstrap the default top-level agent (`GH-0000`) at startup. In an empty
/// company it is created with its employee id as the initial display name (the
/// operator can rename it later); existing employees without a default boss
/// are left untouched; an existing `GH-0000` gets L3 when missing.
pub fn ensure_default_boss(config_root: &Path) -> Result<(), String> {
    let data_dir = config_root.join("agent-company");
    std::fs::create_dir_all(&data_dir).map_err(|error| format!("无法创建公司数据目录：{error}"))?;
    let mut permissions = CompanyPermissions::open(&data_dir.join("agent_company.db"))
        .map_err(|error| format!("无法打开公司权限库：{error}"))?;
    let directory = EmployeeDirectory::open_at(config_root)
        .map_err(|error| format!("无法打开员工总览：{error}"))?;
    let snapshot = directory
        .snapshot()
        .map_err(|error| format!("无法读取员工总览：{error}"))?;
    let id = graphite_company_model::EmployeeId::parse(DEFAULT_BOSS_ID)
        .map_err(|error| error.to_string())?;
    if snapshot.employee(&id).is_none() {
        if !snapshot.employees.is_empty() {
            return Ok(());
        }
        let edit = pg_employee::directory::EmployeeEdit {
            name: DEFAULT_BOSS_ID.to_owned(),
            direction: "总控".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        };
        directory
            .add_employee(
                &id,
                graphite_company_model::EmploymentStatus::Active,
                None,
                &edit,
            )
            .map_err(|error| format!("无法创建默认总智能体 {DEFAULT_BOSS_ID}：{error}"))?;
    }
    let has_level = permissions
        .employee_level(DEFAULT_BOSS_ID)
        .map_err(|error| error.to_string())?
        .is_some();
    if !has_level {
        permissions
            .set_employee_level("operator", DEFAULT_BOSS_ID, LEVEL_BOSS)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

impl CompanyRuntime {
    /// Open the company database and overview snapshot for `employee_id`.
    /// `GH-0000` (the default top-level agent) is bootstrapped to L3 when no
    /// explicit level exists yet. A company without `GH-0000` keeps the legacy
    /// single-agent bootstrap for `GH-0001`; every other employee defaults to L1.
    pub fn open_at(config_root: &Path, employee_id: &str) -> Result<Self, String> {
        Self::open_at_with_message_depth(config_root, employee_id, 0)
    }

    pub fn open_at_with_message_depth(
        config_root: &Path,
        employee_id: &str,
        message_depth: u8,
    ) -> Result<Self, String> {
        let data_dir = config_root.join("agent-company");
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| format!("无法创建公司数据目录：{error}"))?;
        let mut permissions = CompanyPermissions::open(&data_dir.join("agent_company.db"))
            .map_err(|error| format!("无法打开公司权限库：{error}"))?;
        let directory = EmployeeDirectory::open_at(config_root)
            .map_err(|error| format!("无法打开员工总览：{error}"))?;
        let snapshot = directory
            .snapshot()
            .map_err(|error| format!("无法读取员工总览：{error}"))?;
        let has_explicit_level = permissions
            .employee_level(employee_id)
            .map_err(|error| error.to_string())?
            .is_some();
        if !has_explicit_level {
            let default_boss_known = graphite_company_model::EmployeeId::parse(DEFAULT_BOSS_ID)
                .ok()
                .is_some_and(|id| snapshot.employee(&id).is_some())
                || permissions
                    .employee_level(DEFAULT_BOSS_ID)
                    .map_err(|error| error.to_string())?
                    .is_some();
            let is_default_boss = employee_id == DEFAULT_BOSS_ID;
            let legacy_single_agent = employee_id == "GH-0001" && !default_boss_known;
            if is_default_boss || legacy_single_agent {
                permissions
                    .set_employee_level("operator", employee_id, LEVEL_BOSS)
                    .map_err(|error| error.to_string())?;
            }
        }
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
            message_depth,
            session_events: None,
        };
        let registry = Arc::new(CompanyToolRegistry::with_plugins(config_root));
        Ok(Self {
            profile,
            access,
            context,
            registry,
            level,
        })
    }

    /// Replace the registry with one that also contains this runtime's MCP tools.
    /// The bridge is already empty when the employee lacks `company.mcp.use`.
    pub fn attach_mcp_bridge(&mut self, bridge: Arc<McpToolBridge>) {
        if bridge.specs().is_empty() {
            return;
        }
        let config_root = self.context.workspace.config_root.clone();
        self.registry = Arc::new(CompanyToolRegistry::with_plugins_and_mcp(
            &config_root,
            bridge,
        ));
    }

    pub fn has_capability(&self, capability: &str) -> bool {
        self.access.is_operator
            || ToolCapability::parse(capability)
                .is_ok_and(|capability| self.access.capabilities.contains(&capability))
    }

    pub fn into_dispatcher(self) -> CompanyDispatcher {
        self.into_dispatcher_with_loaded(Vec::new())
    }

    pub fn into_dispatcher_with_loaded(self, loaded: Vec<String>) -> CompanyDispatcher {
        self.registry
            .dispatcher_with_loaded(self.profile, self.access, self.context, loaded)
    }
}

pub use super::company_dispatcher::CompanyDispatcher;

#[cfg(test)]
#[path = "company_tools_tests.rs"]
mod tests;
