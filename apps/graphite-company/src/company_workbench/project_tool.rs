//! Company project node tools backed by independent project canvases.

use graphite_company_model::Priority;
use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_employee::directory::compat::DirectoryCompany;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;
use super::project_github::{self, CloneProjectInput};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectOp {
    Query,
    Register,
    Update,
    Archive,
    Delete,
    Clone,
}

impl ProjectOp {
    pub const ALL: [Self; 6] = [
        Self::Query,
        Self::Register,
        Self::Update,
        Self::Archive,
        Self::Delete,
        Self::Clone,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.project.query",
            Self::Register => "company.project.register",
            Self::Update => "company.project.update",
            Self::Archive => "company.project.archive",
            Self::Delete => "company.project.delete",
            Self::Clone => "company.project.clone",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::PROJECT_READ,
            Self::Register | Self::Update | Self::Archive | Self::Delete | Self::Clone => {
                capabilities::PROJECT_MANAGE
            }
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Register | Self::Update | Self::Archive => ToolRisk::Write,
            Self::Delete => ToolRisk::Destructive,
            Self::Clone => ToolRisk::Network,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "List registered company project nodes or inspect one project node by PRJ id/name. Project nodes store the absolute root path, default branch (auto-detected when the directory is a Git repository), description and priority used by developer tools."
            }
            Self::Register => {
                "Register a real local project directory as a project node (PRJ-xxxx) on its own company project canvas. Validates the absolute path and detects the Git branch when it is a Git repository. Set create_dir=true to create the directory when it does not exist yet. Optional priority is low, normal, high or urgent (defaults to normal). Requires company.project.manage."
            }
            Self::Update => {
                "Update fields of a project node. Omitted fields stay unchanged; default_branch/description may be cleared with an empty string. Priority accepts low, normal, high or urgent. Requires company.project.manage."
            }
            Self::Archive => {
                "Archive or restore a project node (action=archive|restore). Archived projects remain in the project list but are marked inactive. Requires company.project.manage."
            }
            Self::Delete => {
                "Permanently remove a project node from its project canvas. This only removes the node record and never deletes the real project directory. Requires user approval."
            }
            Self::Clone => {
                "Clone a GitHub repository into a local directory and register it as a project node. Set fork=true to fork the repository first (for developing third-party GitHub projects) and add the original repository as the upstream remote so task pull requests target it. Requires company.project.manage and user approval."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "get"]},
                    "project_id": {"type": "string", "description": "Project id (PRJ-xxxx) or exact project name for action=get."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Register => json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "root_path": {"type": "string", "description": "Absolute path to the real project directory."},
                    "create_dir": {"type": "boolean", "description": "Create the directory (recursively) before registering when it does not exist."},
                    "default_branch": {"type": "string", "description": "Optional Git base branch; detected when omitted for a Git repository."},
                    "description": {"type": "string"},
                    "priority": {"type": "string", "enum": ["low", "normal", "high", "urgent"], "description": "Optional priority; defaults to normal."}
                },
                "required": ["name", "root_path"],
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "project_id": {"type": "string"},
                    "name": {"type": "string"},
                    "root_path": {"type": "string"},
                    "default_branch": {"type": "string"},
                    "description": {"type": "string"},
                    "priority": {"type": "string", "enum": ["low", "normal", "high", "urgent"]}
                },
                "required": ["project_id"],
                "additionalProperties": false
            }),
            Self::Archive => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["archive", "restore"]},
                    "project_id": {"type": "string"}
                },
                "required": ["action", "project_id"],
                "additionalProperties": false
            }),
            Self::Delete => json!({
                "type": "object",
                "properties": {"project_id": {"type": "string"}},
                "required": ["project_id"],
                "additionalProperties": false
            }),
            Self::Clone => json!({
                "type": "object",
                "properties": {
                    "repository": {"type": "string", "description": "GitHub repository owner/name or URL."},
                    "root_path": {"type": "string", "description": "Absolute destination directory (must be empty or not exist)."},
                    "fork": {"type": "boolean", "description": "Fork the repository first and set upstream to the original."},
                    "name": {"type": "string", "description": "Project display name; defaults to repository name."},
                    "description": {"type": "string"},
                    "default_branch": {"type": "string", "description": "Default branch; detected from the clone when omitted."},
                    "priority": {"type": "string", "enum": ["low", "normal", "high", "urgent"], "description": "Optional priority; defaults to normal."}
                },
                "required": ["repository", "root_path"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct ProjectTool {
    op: ProjectOp,
}

impl ProjectTool {
    pub fn all() -> Vec<Self> {
        ProjectOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: ProjectOp) -> Self {
        Self { op }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ProjectArgs {
    Query(ProjectQueryArgs),
    Register(ProjectRegisterArgs),
    Update(ProjectUpdateArgs),
    Archive(ProjectArchiveArgs),
    Delete(ProjectDeleteArgs),
    Clone(ProjectCloneArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectQueryArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectRegisterArgs {
    pub name: String,
    pub root_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_dir: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectUpdateArgs {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectArchiveArgs {
    pub action: String,
    pub project_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectDeleteArgs {
    pub project_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectCloneArgs {
    pub repository: String,
    pub root_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

impl Tool<CompanyPermissionContext> for ProjectTool {
    type Args = ProjectArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        match self.op {
            ProjectOp::Query => schema_for_type::<ProjectQueryArgs>(),
            ProjectOp::Register => schema_for_type::<ProjectRegisterArgs>(),
            ProjectOp::Update => schema_for_type::<ProjectUpdateArgs>(),
            ProjectOp::Archive => schema_for_type::<ProjectArchiveArgs>(),
            ProjectOp::Delete => schema_for_type::<ProjectDeleteArgs>(),
            ProjectOp::Clone => schema_for_type::<ProjectCloneArgs>(),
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

    fn parse_args(&self, arguments: Value) -> AgentResult<ProjectArgs> {
        match self.op {
            ProjectOp::Query => serde_json::from_value::<ProjectQueryArgs>(arguments)
                .map(ProjectArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            ProjectOp::Register => serde_json::from_value::<ProjectRegisterArgs>(arguments)
                .map(ProjectArgs::Register)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            ProjectOp::Update => serde_json::from_value::<ProjectUpdateArgs>(arguments)
                .map(ProjectArgs::Update)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            ProjectOp::Archive => serde_json::from_value::<ProjectArchiveArgs>(arguments)
                .map(ProjectArgs::Archive)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            ProjectOp::Delete => serde_json::from_value::<ProjectDeleteArgs>(arguments)
                .map(ProjectArgs::Delete)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            ProjectOp::Clone => serde_json::from_value::<ProjectCloneArgs>(arguments)
                .map(ProjectArgs::Clone)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: ProjectArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match args {
            ProjectArgs::Query(args) => query(ctx, &args)?,
            ProjectArgs::Register(args) => register(ctx, &args)?,
            ProjectArgs::Update(args) => update(ctx, &args)?,
            ProjectArgs::Archive(args) => archive(ctx, &args)?,
            ProjectArgs::Delete(args) => delete(ctx, &args)?,
            ProjectArgs::Clone(args) => clone_project(ctx, &args)?,
        };
        Ok(ToolOutput::json(value))
    }
}

fn clone_project(
    ctx: &mut CompanyPermissionContext,
    args: &ProjectCloneArgs,
) -> AgentResult<Value> {
    let repository = required_str(&args.repository, "repository")?;
    let root_path = required_str(&args.root_path, "root_path")?;
    let fork = args.fork.unwrap_or(false);
    let name = args.name.as_deref().map(str::trim);
    let description = args.description.as_deref().map(str::trim);
    let default_branch = args.default_branch.as_deref().map(str::trim);
    let priority = optional_priority(args.priority.as_deref())?.unwrap_or_default();
    let input = CloneProjectInput {
        repository,
        root_path,
        fork,
        name,
        description,
        default_branch,
        priority,
    };
    let cloned =
        project_github::clone_project(&ctx.workspace.config_root, &input).map_err(tool_error)?;
    let detail = format!(
        "repository={} root={} fork={} target={}",
        cloned.repository, root_path, cloned.fork, cloned.target_repository
    );
    audit(
        ctx,
        &cloned.project.project_id,
        "project.clone",
        Some(&detail),
    )?;
    Ok(json!({
        "project_id": cloned.project.project_id,
        "project": cloned.project,
        "repository": cloned.repository.full_name(),
        "target_repository": cloned.target_repository.full_name(),
        "fork": cloned.fork
    }))
}

fn query(ctx: &CompanyPermissionContext, args: &ProjectQueryArgs) -> AgentResult<Value> {
    let company = open_company(ctx)?;
    match args.action.trim() {
        "list" => {
            let projects = company.projects().map_err(tool_error)?;
            Ok(json!({"count": projects.len(), "projects": projects}))
        }
        "get" => {
            let key = required_str(args.project_id.as_deref().unwrap_or(""), "project_id")?;
            let project = company.project(key).map_err(tool_error)?;
            Ok(json!({"project": project}))
        }
        other => Err(invalid(&format!("unknown action {other}"))),
    }
}

fn register(ctx: &mut CompanyPermissionContext, args: &ProjectRegisterArgs) -> AgentResult<Value> {
    let name = required_str(&args.name, "name")?;
    let root = required_str(&args.root_path, "root_path")?;
    let create_dir = args.create_dir.unwrap_or(false);
    if create_dir {
        let path = std::path::Path::new(root.trim());
        if !path.is_absolute() {
            return Err(invalid("project root_path must be absolute"));
        }
        if !path.exists() {
            std::fs::create_dir_all(path)
                .map_err(|error| invalid(&format!("create project directory failed: {error}")))?;
        }
    }
    let branch = args.default_branch.as_deref().map(str::trim).unwrap_or("");
    let description = args.description.as_deref().map(str::trim).unwrap_or("");
    let priority = optional_priority(args.priority.as_deref())?.unwrap_or_default();
    let company = open_company(ctx)?;
    let id = company
        .add_project(name, root, branch, description, priority)
        .map_err(tool_error)?;
    audit(
        ctx,
        &id,
        "project.create",
        Some(&format!(
            "name={name} root={root} priority={}",
            priority.as_str()
        )),
    )?;
    let project = company.project(&id).map_err(tool_error)?;
    Ok(json!({"project_id": id, "project": project}))
}

fn update(ctx: &mut CompanyPermissionContext, args: &ProjectUpdateArgs) -> AgentResult<Value> {
    let id = required_str(&args.project_id, "project_id")?.to_owned();
    let company = open_company(ctx)?;
    let current = company.project(&id).map_err(tool_error)?;
    let name = args.name.as_deref().map(str::trim).unwrap_or(&current.name);
    let root = args
        .root_path
        .as_deref()
        .map(str::trim)
        .unwrap_or(&current.root_path);
    let branch = args
        .default_branch
        .as_deref()
        .map(str::trim)
        .unwrap_or(&current.default_branch);
    let description = args
        .description
        .as_deref()
        .map(str::trim)
        .unwrap_or(&current.description);
    let priority = optional_priority(args.priority.as_deref())?.unwrap_or(current.priority);
    company
        .update_project(
            &current.project_id,
            name,
            root,
            branch,
            description,
            priority,
        )
        .map_err(tool_error)?;
    audit(
        ctx,
        &current.project_id,
        "project.update",
        Some(&format!(
            "name={name} root={root} priority={}",
            priority.as_str()
        )),
    )?;
    let project = company.project(&current.project_id).map_err(tool_error)?;
    Ok(json!({"project": project}))
}

fn archive(ctx: &mut CompanyPermissionContext, args: &ProjectArchiveArgs) -> AgentResult<Value> {
    let archives = match required_str(&args.action, "action")? {
        "archive" => true,
        "restore" => false,
        other => return Err(invalid(&format!("unknown action {other}"))),
    };
    let key = required_str(&args.project_id, "project_id")?;
    let company = open_company(ctx)?;
    let current = company.project(key).map_err(tool_error)?;
    company
        .set_project_archived(&current.project_id, archives)
        .map_err(tool_error)?;
    audit(
        ctx,
        &current.project_id,
        if archives {
            "project.archive"
        } else {
            "project.restore"
        },
        Some(&format!("project={}", current.project_id)),
    )?;
    let project = company.project(&current.project_id).map_err(tool_error)?;
    Ok(json!({"project": project}))
}

fn delete(ctx: &mut CompanyPermissionContext, args: &ProjectDeleteArgs) -> AgentResult<Value> {
    let key = required_str(&args.project_id, "project_id")?;
    let company = open_company(ctx)?;
    let current = company.project(key).map_err(tool_error)?;
    company
        .delete_project(&current.project_id)
        .map_err(tool_error)?;
    audit(
        ctx,
        &current.project_id,
        "project.delete",
        Some(&format!("name={} root={}", current.name, current.root_path)),
    )?;
    Ok(json!({
        "project_id": current.project_id,
        "status": "deleted",
    }))
}

fn open_company(ctx: &CompanyPermissionContext) -> AgentResult<DirectoryCompany> {
    ctx.workspace.data_dir().map_err(tool_error)?;
    DirectoryCompany::open_at(&ctx.workspace.config_root).map_err(tool_error)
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
            Some(capabilities::PROJECT_MANAGE),
            detail,
        )
        .map_err(|error| tool_error(error.to_string()))
}

fn required_str<'a>(value: &'a str, key: &str) -> AgentResult<&'a str> {
    let value = value.trim();
    if value.is_empty() {
        Err(invalid(&format!("{key} must be a non-empty string")))
    } else {
        Ok(value)
    }
}

fn optional_priority(value: Option<&str>) -> AgentResult<Option<Priority>> {
    match value {
        None => Ok(None),
        Some(value) => Priority::parse(value.trim())
            .map(Some)
            .ok_or_else(|| invalid("priority must be low, normal, high or urgent")),
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(message.into())
}

fn tool_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::InvalidArguments(error.to_string())
}

#[cfg(test)]
#[path = "project_tool_tests.rs"]
mod tests;
