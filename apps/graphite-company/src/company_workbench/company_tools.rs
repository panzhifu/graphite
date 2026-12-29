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
use serde_json::{Value, json};

use super::tool_search::{
    TOOL_SEARCH_NAME, description_preview, is_deferred_tool, tool_search_spec,
};

use crate::workspace::agent::worktree_tool::WorktreeTool;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CompanyToolMode {
    /// Hide low-frequency admin tools and defer bulkier low-frequency tools
    /// behind `company.tool.search` while keeping core read/write tools.
    #[default]
    Standard,
    /// Expose every tool permitted by the employee profile and capabilities.
    Full,
}

impl CompanyToolMode {
    pub fn parse(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("full") {
            Self::Full
        } else {
            Self::Standard
        }
    }

    fn allows(self, name: &str) -> bool {
        if self == Self::Full {
            return true;
        }
        !matches!(
            name,
            "company.memory.review"
                | "company.memory.supersede"
                | "company.memory.disable"
                | "company.memory.forget"
                | "company.memory.archive"
        ) && !name.starts_with("company.avatar.")
            && !name.starts_with("company.member.")
            && !name.starts_with("company.message.")
            && !name.starts_with("developer.terminal.")
    }

    fn deferred(self, name: &str) -> bool {
        self == Self::Standard && is_deferred_tool(name)
    }

    fn visible(self, name: &str, loaded: &[String]) -> bool {
        self.allows(name) && (!self.deferred(name) || loaded.iter().any(|item| item == name))
    }
}

/// Company tool registry backed by the single generic runtime registry.
pub struct CompanyToolRegistry {
    runtime: ToolRegistry<CompanyPermissionContext, PermissionAccess>,
    mode: CompanyToolMode,
}

impl Default for CompanyToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyToolRegistry {
    pub fn new() -> Self {
        Self::with_mode(CompanyToolMode::Full)
    }

    pub fn with_mode(mode: CompanyToolMode) -> Self {
        let mut runtime = ToolRegistry::<CompanyPermissionContext, PermissionAccess>::new()
            .with_authorizer(|_, _, _| true)
            .with_capability_gate(|access, capability| access.allows(capability));
        let _ = runtime.register(CompanyPermissionTool);
        for tool in AvatarTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in CodeTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in DocumentTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in MemberTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in MemoryTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in super::message_tool::MessageTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in DepartmentTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in ProjectTool::all() {
            let _ = runtime.register(tool);
        }
        let _ = runtime.register(GithubQueryTool);
        let _ = runtime.register(GithubWriteTool);
        for tool in TaskTool::all() {
            let _ = runtime.register(tool);
        }
        let _ = runtime.register(TaskPullRequestTool);
        let _ = runtime.register(super::skill_tool::SkillLoadTool);
        let _ = runtime.register(PluginInstallTool);
        let _ = runtime.register(ShellTool);
        for tool in ShellJobTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in TerminalTool::all() {
            let _ = runtime.register(tool);
        }
        for tool in SandboxModeTool::all() {
            let _ = runtime.register(tool);
        }
        let _ = runtime.register(WorktreeTool::new());
        Self { runtime, mode }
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
                self.mode.allows(&spec.name) && profile.allows_tool(&spec.name, capability.as_ref())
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
        let all = self.runtime.discover_restricted(access, &restriction);
        let has_deferred = all.iter().any(|spec| self.mode.deferred(&spec.name));
        let mut specs: Vec<ToolSpec> = all
            .into_iter()
            .filter(|spec| self.mode.visible(&spec.name, &[]))
            .collect();
        if has_deferred {
            specs.push(tool_search_spec());
        }
        specs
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
        let loaded = ctx
            .permissions
            .loaded_tools(&ctx.actor)
            .unwrap_or_else(|error| {
                log::warn!(target: "company.tool", "cannot load deferred tools: {error}");
                Vec::new()
            });
        CompanyDispatcher {
            registry: self.clone(),
            profile,
            access,
            resolved,
            loaded: Mutex::new(loaded),
            ctx: Mutex::new(ctx),
        }
    }
}

fn load_tool_mode(config_root: &Path) -> CompanyToolMode {
    use pg_config::ConfigStore as _;
    let store = pg_config::FileConfigStore::new(config_root);
    if !store.path().exists() {
        return CompanyToolMode::Full;
    }
    store
        .load()
        .map(|config| CompanyToolMode::parse(&config.ai.tool_mode))
        .unwrap_or_default()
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
        let registry = Arc::new(CompanyToolRegistry::with_mode(load_tool_mode(config_root)));
        Ok(Self {
            profile,
            access,
            context,
            registry,
            level,
        })
    }

    pub fn has_capability(&self, capability: &str) -> bool {
        self.access.is_operator
            || ToolCapability::parse(capability)
                .is_ok_and(|capability| self.access.capabilities.contains(&capability))
    }

    pub fn loaded_deferred_tools(&self) -> Vec<String> {
        self.context
            .permissions
            .loaded_tools(&self.context.actor)
            .unwrap_or_else(|error| {
                log::warn!(target: "company.tool", "cannot read loaded tools: {error}");
                Vec::new()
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
    loaded: Mutex<Vec<String>>,
    ctx: Mutex<CompanyPermissionContext>,
}

impl CompanyDispatcher {
    pub fn profile(&self) -> CompanyProfile {
        self.profile
    }

    pub fn resolved(&self) -> &ResolvedToolSet {
        &self.resolved
    }

    fn deferred_specs(&self) -> Vec<ToolSpec> {
        self.resolved
            .specs()
            .iter()
            .filter(|spec| {
                self.registry.mode.allows(&spec.name) && self.registry.mode.deferred(&spec.name)
            })
            .cloned()
            .collect()
    }

    fn loaded_names(&self) -> Vec<String> {
        self.loaded
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn visible_specs(&self) -> Vec<ToolSpec> {
        let loaded = self.loaded_names();
        let mut specs: Vec<ToolSpec> = self
            .resolved
            .specs()
            .iter()
            .filter(|spec| {
                self.registry.mode.allows(&spec.name) && !self.registry.mode.deferred(&spec.name)
            })
            .cloned()
            .collect();
        let deferred = self.deferred_specs();
        if deferred.is_empty() {
            return specs;
        }
        specs.push(tool_search_spec());
        for name in loaded {
            if let Some(spec) = deferred.iter().find(|spec| spec.name == name) {
                specs.push(spec.clone());
            }
        }
        specs
    }

    fn execute_tool_search(&self, arguments: &Value) -> AgentResult<String> {
        let object = arguments
            .as_object()
            .ok_or_else(|| AgentError::InvalidArguments("arguments must be an object".into()))?;
        if let Some(key) = object
            .keys()
            .find(|key| !matches!(key.as_str(), "action" | "query" | "tools"))
        {
            return Err(AgentError::InvalidArguments(format!(
                "unknown argument {key}"
            )));
        }
        let action = object
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|action| !action.is_empty())
            .ok_or_else(|| AgentError::InvalidArguments("action is required".into()))?;
        let deferred = self.deferred_specs();
        if deferred.is_empty() {
            return Err(AgentError::UnknownTool(TOOL_SEARCH_NAME.into()));
        }
        let value = match action {
            "search" => {
                let query = object
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                let needle = query.to_lowercase();
                let mut matches: Vec<_> = deferred
                    .iter()
                    .filter(|spec| {
                        needle.is_empty()
                            || spec.name.to_lowercase().contains(&needle)
                            || spec.description.to_lowercase().contains(&needle)
                    })
                    .collect();
                matches.sort_by(|left, right| left.name.cmp(&right.name));
                let tools: Vec<_> = matches
                    .into_iter()
                    .map(|spec| {
                        json!({
                            "name": spec.name,
                            "description": description_preview(&spec.description),
                        })
                    })
                    .collect();
                json!({
                    "tools": tools,
                    "hint": "Use action=load with exact tool names."
                })
            }
            "load" => {
                let requested = object
                    .get("tools")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        AgentError::InvalidArguments("tools must be a non-empty array".into())
                    })?;
                if requested.is_empty() {
                    return Err(AgentError::InvalidArguments(
                        "tools must be a non-empty array".into(),
                    ));
                }
                let mut names = Vec::new();
                for value in requested {
                    let name = value
                        .as_str()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .ok_or_else(|| {
                            AgentError::InvalidArguments(
                                "tools entries must be non-empty strings".into(),
                            )
                        })?;
                    if !deferred.iter().any(|spec| spec.name == name) {
                        return Err(AgentError::InvalidArguments(format!(
                            "unknown or non-deferred tool {name}"
                        )));
                    }
                    if !names.iter().any(|existing| existing == name) {
                        names.push(name.to_owned());
                    }
                }
                {
                    let mut loaded = self
                        .loaded
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    for name in &names {
                        if !loaded.contains(name) {
                            loaded.push(name.clone());
                        }
                    }
                }
                if let Ok(ctx) = self.ctx.lock() {
                    for name in &names {
                        if let Err(error) = ctx.permissions.record_loaded_tool(&ctx.actor, name) {
                            log::warn!(target: "company.tool", "cannot persist loaded tool {name}: {error}");
                        }
                    }
                }
                let tools: Vec<_> = names
                    .iter()
                    .filter_map(|name| deferred.iter().find(|spec| &spec.name == name))
                    .map(|spec| {
                        json!({
                            "name": spec.name,
                            "description": description_preview(&spec.description),
                        })
                    })
                    .collect();
                json!({
                    "loaded": names,
                    "tools": tools,
                    "hint": "Loaded tools are callable on the next step."
                })
            }
            other => {
                return Err(AgentError::InvalidArguments(format!(
                    "unsupported action {other}"
                )));
            }
        };
        serde_json::to_string(&value)
            .map_err(|error| AgentError::InvalidArguments(format!("serialize result: {error}")))
    }

    fn execute_call(
        &self,
        name: &str,
        arguments: &Value,
        call: &ToolCall<'_>,
    ) -> AgentResult<String> {
        if name == TOOL_SEARCH_NAME {
            if self.deferred_specs().is_empty() {
                return Err(AgentError::UnknownTool(name.into()));
            }
            return self.execute_tool_search(arguments);
        }
        if !self.visible_specs().iter().any(|spec| spec.name == name) {
            return Err(AgentError::UnknownTool(name.into()));
        }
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
        self.visible_specs()
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        if name == TOOL_SEARCH_NAME {
            return (!self.deferred_specs().is_empty()).then_some(ToolRisk::ReadOnly);
        }
        self.visible_specs()
            .into_iter()
            .find(|spec| spec.name == name)
            .map(|spec| spec.risk)
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        if name == TOOL_SEARCH_NAME {
            return !self.deferred_specs().is_empty();
        }
        if !self.visible_specs().iter().any(|spec| spec.name == name) {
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

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        self.deferred_specs()
            .iter()
            .any(|spec| spec.name == name)
            .then(|| {
                format!(
                    "TOOL_NOT_LOADED: {name} 是延迟加载工具，当前尚未加载；请先调用 company.tool.search action=\"load\" tools=[\"{name}\"]，或把 AI 工具模式切到完整工具"
                )
            })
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
#[path = "company_tools_tests.rs"]
mod tests;
