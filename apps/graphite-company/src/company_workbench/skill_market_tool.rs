//! Agent tools for skill market sources, install/update/uninstall, and
//! bundled skill resource assets.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;
use super::skill_bundle;
use super::skill_market::{self, SkillSource};
use super::skill_store;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillOp {
    Search,
    Install,
    Update,
    Uninstall,
    SetEnabled,
    ReadFile,
    SourceQuery,
    SourceManage,
}

impl SkillOp {
    pub const ALL: [Self; 8] = [
        Self::Search,
        Self::Install,
        Self::Update,
        Self::Uninstall,
        Self::SetEnabled,
        Self::ReadFile,
        Self::SourceQuery,
        Self::SourceManage,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Search => "company.skill.search",
            Self::Install => "company.skill.install",
            Self::Update => "company.skill.update",
            Self::Uninstall => "company.skill.uninstall",
            Self::SetEnabled => "company.skill.set_enabled",
            Self::ReadFile => "company.skill.read_file",
            Self::SourceQuery => "company.skill.source.query",
            Self::SourceManage => "company.skill.source.manage",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Search | Self::ReadFile | Self::SourceQuery => capabilities::SKILL_READ,
            _ => capabilities::SKILL_MANAGE,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Search | Self::ReadFile | Self::SourceQuery => ToolRisk::ReadOnly,
            Self::SetEnabled => ToolRisk::Write,
            Self::Uninstall => ToolRisk::Destructive,
            Self::Install | Self::Update | Self::SourceManage => ToolRisk::Network,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Search => {
                "List installed company skills and search configured skill market sources (local directories, GitHub repositories and JSON registries). Optional query filters by id/title/description; source_id restricts market results to one source. Installed entries include skill_document_id, the id on the skills canvas; use company.skill.load or company.skill.read_file for skill documents, never company.document.query."
            }
            Self::Install => {
                "Install or update a skill from a configured market source into the standalone company skills canvas, including its SKILL.md and references/scripts/assets resource assets. Requires company.skill.manage and user approval."
            }
            Self::Update => {
                "Re-fetch an installed skill from its recorded market source and update it when the source changed. Refuses locally modified skills unless force=true is set. Requires company.skill.manage and user approval."
            }
            Self::Uninstall => {
                "Remove an installed skill node and its index mapping. Refuses while the skill is assigned to any employee. Requires company.skill.manage and user approval."
            }
            Self::SetEnabled => {
                "Enable or disable an installed skill. Disabled skills are hidden from knowledge summaries and company.skill.load. Requires company.skill.manage."
            }
            Self::ReadFile => {
                "Read a bundled resource file (examples/..., references/..., scripts/..., assets/... or another bundled directory) of a skill assigned to the calling employee. Returns UTF-8 text or base64 for binary resources up to 512 KiB."
            }
            Self::SourceQuery => {
                "List configured skill market sources (local directory, GitHub repository, or JSON registry)."
            }
            Self::SourceManage => {
                "Add, remove or synchronize skill market sources. action=add requires kind and source_id plus path (local), repo (github) or url (registry); action=remove requires source_id; action=sync refreshes the source cache (or all sources when source_id is omitted). Requires company.skill.manage and user approval."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Search => json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "source_id": {"type": "string"}
                },
                "additionalProperties": false
            }),
            Self::Install => json!({
                "type": "object",
                "properties": {
                    "source_id": {"type": "string"},
                    "skill_id": {"type": "string"},
                    "path": {"type": "string", "description": "Optional candidate path from search when multiple sources contain the same skill id."}
                },
                "required": ["source_id", "skill_id"],
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "skill_id": {"type": "string"},
                    "force": {"type": "boolean", "description": "Overwrite a locally modified skill with the source version."}
                },
                "required": ["skill_id"],
                "additionalProperties": false
            }),
            Self::Uninstall => json!({
                "type": "object",
                "properties": {"skill_id": {"type": "string"}},
                "required": ["skill_id"],
                "additionalProperties": false
            }),
            Self::SetEnabled => json!({
                "type": "object",
                "properties": {
                    "skill_id": {"type": "string"},
                    "enabled": {"type": "boolean"}
                },
                "required": ["skill_id", "enabled"],
                "additionalProperties": false
            }),
            Self::ReadFile => json!({
                "type": "object",
                "properties": {
                    "skill_id": {"type": "string"},
                    "path": {"type": "string", "description": "Resource path such as references/guide.md"}
                },
                "required": ["skill_id", "path"],
                "additionalProperties": false
            }),
            Self::SourceQuery => json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            Self::SourceManage => json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["add", "remove", "sync"],
                        "description": "add: add a source (requires kind and source_id plus path for local, repo for github, or url for registry); remove: delete a source (requires source_id); sync: refresh cached source (source_id optional, omitted syncs all)."
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["local", "github", "registry"],
                        "description": "Source kind for action=add. local requires path; github requires repo; registry requires url."
                    },
                    "source_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Unique source id. Required for action=add and action=remove; optional for action=sync."
                    },
                    "path": {
                        "type": "string",
                        "description": "Local directory path when action=add and kind=local; optional subdirectory for github."
                    },
                    "repo": {
                        "type": "string",
                        "description": "GitHub repository (owner/name or URL) when action=add and kind=github."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Optional branch for action=add and kind=github."
                    },
                    "url": {
                        "type": "string",
                        "description": "Registry JSON URL when action=add and kind=registry."
                    }
                },
                "required": ["action"],
                "oneOf": [
                    {
                        "properties": {
                            "action": {"enum": ["add"]},
                            "kind": {"enum": ["local"]}
                        },
                        "required": ["action", "kind", "source_id", "path"]
                    },
                    {
                        "properties": {
                            "action": {"enum": ["add"]},
                            "kind": {"enum": ["github"]}
                        },
                        "required": ["action", "kind", "source_id", "repo"]
                    },
                    {
                        "properties": {
                            "action": {"enum": ["add"]},
                            "kind": {"enum": ["registry"]}
                        },
                        "required": ["action", "kind", "source_id", "url"]
                    },
                    {
                        "properties": {"action": {"enum": ["remove"]}},
                        "required": ["action", "source_id"]
                    },
                    {
                        "properties": {"action": {"enum": ["sync"]}},
                        "required": ["action"]
                    }
                ],
                "additionalProperties": false
            }),
        }
    }
}

pub struct SkillMarketTool {
    op: SkillOp,
}

impl SkillMarketTool {
    pub fn all() -> Vec<Self> {
        SkillOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: SkillOp) -> Self {
        Self { op }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum SkillMarketArgs {
    Search(SkillSearchArgs),
    Install(SkillInstallArgs),
    Update(SkillUpdateArgs),
    Uninstall(SkillUninstallArgs),
    SetEnabled(SkillSetEnabledArgs),
    ReadFile(SkillReadFileArgs),
    SourceQuery(SkillSourceQueryArgs),
    SourceManage(SkillSourceManageArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillSearchArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillInstallArgs {
    pub source_id: String,
    pub skill_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillUpdateArgs {
    pub skill_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillUninstallArgs {
    pub skill_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillSetEnabledArgs {
    pub skill_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillReadFileArgs {
    pub skill_id: String,
    #[schemars(description = "Resource path such as references/guide.md")]
    pub path: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillSourceQueryArgs {}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillSourceManageArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Tool<CompanyPermissionContext> for SkillMarketTool {
    type Args = SkillMarketArgs;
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

    fn parse_args(&self, arguments: Value) -> AgentResult<SkillMarketArgs> {
        match self.op {
            SkillOp::Search => serde_json::from_value::<SkillSearchArgs>(arguments)
                .map(SkillMarketArgs::Search)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::Install => serde_json::from_value::<SkillInstallArgs>(arguments)
                .map(SkillMarketArgs::Install)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::Update => serde_json::from_value::<SkillUpdateArgs>(arguments)
                .map(SkillMarketArgs::Update)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::Uninstall => serde_json::from_value::<SkillUninstallArgs>(arguments)
                .map(SkillMarketArgs::Uninstall)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::SetEnabled => serde_json::from_value::<SkillSetEnabledArgs>(arguments)
                .map(SkillMarketArgs::SetEnabled)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::ReadFile => serde_json::from_value::<SkillReadFileArgs>(arguments)
                .map(SkillMarketArgs::ReadFile)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::SourceQuery => serde_json::from_value::<SkillSourceQueryArgs>(arguments)
                .map(SkillMarketArgs::SourceQuery)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            SkillOp::SourceManage => serde_json::from_value::<SkillSourceManageArgs>(arguments)
                .map(SkillMarketArgs::SourceManage)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: SkillMarketArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = execute(ctx, self.op, args)?;
        Ok(ToolOutput::json(value))
    }
}

fn execute(
    ctx: &mut CompanyPermissionContext,
    op: SkillOp,
    args: SkillMarketArgs,
) -> AgentResult<Value> {
    let root = &ctx.workspace.config_root;
    match (op, args) {
        (SkillOp::Search, SkillMarketArgs::Search(args)) => {
            let query = optional_str(args.query.as_deref());
            let source_id = optional_str(args.source_id.as_deref());
            let mut installed = Vec::new();
            for document in skill_store::list_skills(root).map_err(tool_error)? {
                let Some(skill) = &document.skill else {
                    continue;
                };
                if let Some(query) = query
                    && !format!(
                        "{} {} {}",
                        skill.skill_id, document.title, skill.description
                    )
                    .to_lowercase()
                    .contains(&query.to_lowercase())
                {
                    continue;
                }
                installed.push(json!({
                    "skill_id": skill.skill_id,
                    "title": document.title,
                    "description": skill.description,
                    "version": skill.version,
                    "enabled": skill.enabled,
                    "global": skill.global,
                    "always_load": skill.always_load,
                    "source_kind": skill.source_kind,
                    "source_uri": skill.source_uri,
                    "checksum": skill.checksum,
                    "resource_count": skill.resource_count,
                    "skill_document_id": document.document_id.to_string(),
                }));
            }
            let market = skill_market::search_market(root, query, source_id).map_err(tool_error)?;
            Ok(json!({
                "installed": installed,
                "market": serde_json::to_value(market).map_err(|error| invalid(format!("serialize market: {error}")))?,
            }))
        }
        (SkillOp::Install, SkillMarketArgs::Install(args)) => {
            let source_id = required_str(&args.source_id, "source_id")?;
            let skill_id = required_str(&args.skill_id, "skill_id")?;
            let path = optional_str(args.path.as_deref());
            let outcome = skill_market::install_from_source(root, source_id, skill_id, path)
                .map_err(|error| tool_error_with(op.name(), error))?;
            audit(
                ctx,
                skill_id,
                "skill.install",
                &format!(
                    "source={source_id} updated={} up_to_date={}",
                    outcome.updated, outcome.up_to_date
                ),
            );
            serde_json::to_value(outcome)
                .map_err(|error| invalid(format!("serialize result: {error}")))
        }
        (SkillOp::Update, SkillMarketArgs::Update(args)) => {
            let skill_id = required_str(&args.skill_id, "skill_id")?;
            let outcome = skill_market::update_skill(root, skill_id, args.force)
                .map_err(|error| tool_error_with(op.name(), error))?;
            audit(
                ctx,
                skill_id,
                "skill.update",
                &format!(
                    "updated={} up_to_date={}",
                    outcome.updated, outcome.up_to_date
                ),
            );
            serde_json::to_value(outcome)
                .map_err(|error| invalid(format!("serialize result: {error}")))
        }
        (SkillOp::Uninstall, SkillMarketArgs::Uninstall(args)) => {
            let skill_id = required_str(&args.skill_id, "skill_id")?;
            let document = skill_bundle::uninstall_skill(root, skill_id)
                .map_err(|error| tool_error_with(op.name(), error))?;
            audit(ctx, skill_id, "skill.uninstall", "ok");
            Ok(json!({
                "uninstalled": skill_id,
                "skill_document_id": document.document_id.to_string(),
                "title": document.title,
            }))
        }
        (SkillOp::SetEnabled, SkillMarketArgs::SetEnabled(args)) => {
            let skill_id = required_str(&args.skill_id, "skill_id")?;
            let enabled = args.enabled;
            let document = skill_bundle::set_skill_enabled(root, skill_id, enabled)
                .map_err(|error| tool_error_with(op.name(), error))?;
            audit(
                ctx,
                skill_id,
                if enabled {
                    "skill.enable"
                } else {
                    "skill.disable"
                },
                "ok",
            );
            Ok(json!({
                "skill_id": skill_id,
                "enabled": enabled,
                "skill_document_id": document.document_id.to_string(),
                "title": document.title,
            }))
        }
        (SkillOp::ReadFile, SkillMarketArgs::ReadFile(args)) => {
            let skill_id = required_str(&args.skill_id, "skill_id")?;
            let path = required_str(&args.path, "path")?;
            skill_bundle::read_skill_resource(root, &ctx.actor, skill_id, path)
                .map_err(|error| tool_error_with(op.name(), error))
        }
        (SkillOp::SourceQuery, SkillMarketArgs::SourceQuery(_)) => {
            let sources = skill_market::read_sources(root).map_err(tool_error)?;
            Ok(json!({
                "sources": serde_json::to_value(sources).map_err(|error| invalid(format!("serialize sources: {error}")))?,
                "path": skill_market::sources_path(root).to_string_lossy(),
            }))
        }
        (SkillOp::SourceManage, SkillMarketArgs::SourceManage(args)) => {
            let action = required_str(&args.action, "action")?;
            match action {
                "add" => {
                    let kind = required_str(args.kind.as_deref().unwrap_or(""), "kind")?;
                    let id = required_str(args.source_id.as_deref().unwrap_or(""), "source_id")?;
                    let source = match kind {
                        "local" => SkillSource::Local {
                            id: id.to_owned(),
                            path: required_str(args.path.as_deref().unwrap_or(""), "path")?
                                .to_owned(),
                        },
                        "github" => SkillSource::GitHub {
                            id: id.to_owned(),
                            repo: required_str(args.repo.as_deref().unwrap_or(""), "repo")?
                                .to_owned(),
                            branch: optional_str(args.branch.as_deref())
                                .unwrap_or_default()
                                .to_owned(),
                            path: optional_str(args.path.as_deref())
                                .unwrap_or_default()
                                .to_owned(),
                        },
                        "registry" => SkillSource::Registry {
                            id: id.to_owned(),
                            url: required_str(args.url.as_deref().unwrap_or(""), "url")?.to_owned(),
                        },
                        other => return Err(invalid(format!("unsupported source kind {other}"))),
                    };
                    let sources = skill_market::add_source(root, source)
                        .map_err(|error| tool_error_with(op.name(), error))?;
                    audit(ctx, id, "skill.source.add", kind);
                    Ok(json!({
                        "added": id,
                        "sources": serde_json::to_value(sources).map_err(|error| invalid(format!("serialize sources: {error}")))?,
                    }))
                }
                "remove" => {
                    let source_id =
                        required_str(args.source_id.as_deref().unwrap_or(""), "source_id")?;
                    let sources = skill_market::remove_source(root, source_id)
                        .map_err(|error| tool_error_with(op.name(), error))?;
                    audit(ctx, source_id, "skill.source.remove", "ok");
                    Ok(json!({
                        "removed": source_id,
                        "sources": serde_json::to_value(sources).map_err(|error| invalid(format!("serialize sources: {error}")))?,
                    }))
                }
                "sync" => {
                    let source_id = optional_str(args.source_id.as_deref());
                    let reports = skill_market::sync_source(root, source_id)
                        .map_err(|error| tool_error_with(op.name(), error))?;
                    audit(ctx, source_id.unwrap_or("all"), "skill.source.sync", "ok");
                    Ok(json!({
                        "synced": serde_json::to_value(reports).map_err(|error| invalid(format!("serialize reports: {error}")))?,
                    }))
                }
                other => Err(invalid(format!(
                    "unsupported action {other}; valid actions: add, remove, sync"
                ))),
            }
        }
        _ => Err(invalid("tool arguments do not match operation")),
    }
}

fn audit(ctx: &mut CompanyPermissionContext, target: &str, action: &str, detail: &str) {
    let _ = ctx.permissions.record_audit(
        &ctx.actor,
        target,
        action,
        Some(capabilities::SKILL_MANAGE),
        Some(detail),
    );
}

fn required_str<'a>(value: &'a str, key: &str) -> AgentResult<&'a str> {
    let value = value.trim();
    if value.is_empty() {
        Err(invalid(format!("{key} must be a non-empty string")))
    } else {
        Ok(value)
    }
}

fn optional_str(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn invalid(message: impl Into<String>) -> AgentError {
    AgentError::InvalidArguments(message.into())
}

fn tool_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::ToolFailed {
        name: "company.skill".into(),
        message: error.to_string(),
    }
}

fn tool_error_with(name: &str, error: impl std::fmt::Display) -> AgentError {
    AgentError::ToolFailed {
        name: name.into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::OrganizationPolicy;
    use crate::company_workbench::permissions::CompanyPermissions;
    use crate::company_workbench::workspace_store::CompanyWorkspace;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
    use std::fs;

    fn tool(op: SkillOp) -> SkillMarketTool {
        SkillMarketTool::all()
            .into_iter()
            .find(|tool| tool.op == op)
            .unwrap()
    }

    fn call(
        ctx: &mut CompanyPermissionContext,
        op: SkillOp,
        arguments: Value,
    ) -> AgentResult<String> {
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let tool = tool(op);
        let args = tool.parse_args(arguments)?;
        let output = tool.execute(ctx, &call, args)?;
        output
            .render_text()
            .map_err(|message| AgentError::ToolFailed {
                name: tool.name().into(),
                message,
            })
    }

    #[test]
    fn market_tools_manage_sources_install_resources_and_enable_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config");
        let _directory = EmployeeDirectory::open_at(&root).unwrap();
        let company = DirectoryCompany::open_at(&root).unwrap();
        let employee_id = company
            .add_trial(&StaffEdit {
                name: "测试员工".into(),
                direction: "测试".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: vec!["demo-skill".into()],
            })
            .unwrap();
        let market = dir.path().join("market");
        let package = market.join("demo");
        fs::create_dir_all(package.join("references")).unwrap();
        fs::write(
            package.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: 演示技能\nversion: 1.0.0\n---\n\n# 演示技能\n\n正文",
        )
        .unwrap();
        fs::write(package.join("references/a.md"), "ref").unwrap();
        let mut ctx = CompanyPermissionContext {
            actor: employee_id,
            permissions: CompanyPermissions::in_memory().unwrap(),
            org: OrganizationPolicy::new(),
            workspace: CompanyWorkspace::new(&root),
            session_events: None,
        };
        call(
            &mut ctx,
            SkillOp::SourceManage,
            json!({
                "action": "add",
                "kind": "local",
                "source_id": "local-dev",
                "path": market.to_string_lossy()
            }),
        )
        .unwrap();
        let search = call(
            &mut ctx,
            SkillOp::Search,
            json!({"query": "演示", "source_id": "local-dev"}),
        )
        .unwrap();
        assert!(search.contains("demo-skill"));
        let installed = call(
            &mut ctx,
            SkillOp::Install,
            json!({"source_id": "local-dev", "skill_id": "demo-skill"}),
        )
        .unwrap();
        assert!(installed.contains("\"resource_count\":1"));
        assert!(installed.contains("\"skill_document_id\""));
        assert!(!installed.contains("\"document_id\""));
        let file = call(
            &mut ctx,
            SkillOp::ReadFile,
            json!({"skill_id": "demo-skill", "path": "references/a.md"}),
        )
        .unwrap();
        assert!(file.contains("ref"));
        call(
            &mut ctx,
            SkillOp::SetEnabled,
            json!({"skill_id": "demo-skill", "enabled": false}),
        )
        .unwrap();
        assert!(
            call(
                &mut ctx,
                SkillOp::ReadFile,
                json!({"skill_id": "demo-skill", "path": "references/a.md"}),
            )
            .unwrap_err()
            .to_string()
            .contains("已停用")
        );
        call(
            &mut ctx,
            SkillOp::SetEnabled,
            json!({"skill_id": "demo-skill", "enabled": true}),
        )
        .unwrap();
        let uninstall = call(
            &mut ctx,
            SkillOp::Uninstall,
            json!({"skill_id": "demo-skill"}),
        )
        .unwrap_err()
        .to_string();
        assert!(uninstall.contains("已分配给员工"), "{uninstall}");
    }
}
