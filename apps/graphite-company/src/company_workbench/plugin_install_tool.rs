//! Host-side installer for WASM plugins developed inside a registered project.
//!
//! The employee writes `plugin.toml` and its module inside a project folder
//! (allowed by the sandbox), then this tool validates the bundle and copies
//! only the manifest and module into `<config>/plugins/<id>` outside the
//! sandbox. The next agent request loads the installed plugin tools.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_plugin_host::PluginCatalog;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::code_tool::{jailed_path, resolve_workspace};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const NAME: &str = "company.plugin.install";

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginInstallArgs {
    #[schemars(description = "Registered active project root path or linked worktree path.")]
    pub workspace: String,
    #[schemars(
        description = "Plugin directory relative to workspace (contains plugin.toml); defaults to the workspace root."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

pub struct PluginInstallTool;

impl Tool<CompanyPermissionContext> for PluginInstallTool {
    type Args = PluginInstallArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Install or update a WASM plugin from a folder inside a registered company project. `workspace` is a registered project root or worktree and `path` is the plugin folder relative to it (default '.'), containing plugin.toml and its declared module. Validates the manifest, module path, WASM and declared tools, then copies the manifest and module into the app plugin directory so the plugin tools become available on the next request. Requires company.plugin.manage and user approval.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Shell
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::PLUGIN_MANAGE).ok()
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
        args: PluginInstallArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let workspace_arg = args.workspace.trim();
        if workspace_arg.is_empty() {
            return Err(invalid("workspace must be a non-empty string"));
        }
        let relative = args
            .path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(".");
        let workspace = resolve_workspace(ctx, workspace_arg)?;
        let (dir, is_new) = jailed_path(&workspace, relative, false)?;
        if is_new || !dir.is_dir() {
            return Err(invalid(&format!(
                "plugin path is not an existing directory: {relative}"
            )));
        }
        let plugin_root = ctx.workspace.config_root.join("plugins");
        let catalog = PluginCatalog::new(&plugin_root);
        match catalog.install_dir(&dir) {
            Ok(manifest) => {
                let tools: Vec<String> = manifest
                    .tool_descriptors()
                    .map_err(|error| AgentError::ToolFailed {
                        name: NAME.into(),
                        message: error.to_string(),
                    })?
                    .into_iter()
                    .map(|tool| tool.id)
                    .collect();
                let detail = format!("source={relative} tools={}", tools.len());
                let _ = ctx.permissions.record_audit(
                    &ctx.actor,
                    &manifest.id,
                    "plugin.install",
                    Some(capabilities::PLUGIN_MANAGE),
                    Some(&detail),
                );
                let value = json!({
                    "installed": true,
                    "plugin_id": manifest.id,
                    "name": manifest.name,
                    "version": manifest.version,
                    "tools": tools,
                    "hint": "Plugin tools become available on the next request."
                });
                Ok(ToolOutput::json(value))
            }
            Err(error) => {
                let detail = format!("source={relative} error={error}");
                let _ = ctx.permissions.record_audit(
                    &ctx.actor,
                    NAME,
                    "plugin.install",
                    Some(capabilities::PLUGIN_MANAGE),
                    Some(&detail),
                );
                Err(AgentError::ToolFailed {
                    name: NAME.into(),
                    message: format!("install plugin failed: {error}"),
                })
            }
        }
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::OrganizationPolicy;
    use crate::company_workbench::permissions::CompanyPermissions;
    use crate::company_workbench::workspace_store::CompanyWorkspace;
    use graphite_company_model::Priority;
    use pg_agent_core::CancellationToken;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::DirectoryCompany;
    use std::path::Path;

    #[test]
    fn installs_plugin_folder_from_registered_project() {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let project_root = dir.path().join("plugin-project");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/web-search");
        let plugin_dir = project_root.join("plugins/web-search");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::copy(source.join("plugin.toml"), plugin_dir.join("plugin.toml")).unwrap();
        std::fs::copy(source.join("plugin.wat"), plugin_dir.join("plugin.wat")).unwrap();
        let project_branch = "";
        company
            .add_project(
                "插件开发",
                &project_root.to_string_lossy(),
                project_branch,
                "test",
                Priority::Normal,
            )
            .unwrap();
        let mut permissions = CompanyPermissions::in_memory().unwrap();
        permissions
            .set_employee_level("operator", "GH-0001", 3)
            .unwrap();
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org: OrganizationPolicy::new(),
            workspace: CompanyWorkspace::new(dir.path()),
            message_depth: 0,
            session_events: None,
        };
        let tool = PluginInstallTool;
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let output = tool
            .execute(
                &mut ctx,
                &call,
                PluginInstallArgs {
                    workspace: project_root.to_string_lossy().into_owned(),
                    path: Some("plugins/web-search".into()),
                },
            )
            .unwrap()
            .render_text()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["installed"], true);
        assert_eq!(value["plugin_id"], "plugin.web-search");
        assert_eq!(value["tools"][0], "plugin.web-search.search");
        assert!(dir.path().join("plugins/web-search/plugin.toml").is_file());
        assert!(dir.path().join("plugins/web-search/plugin.wat").is_file());
        let catalog = PluginCatalog::new(dir.path().join("plugins"));
        let listed = catalog.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].manifest.id, "plugin.web-search");
        assert!(listed[0].status.is_enabled());
        let audit = ctx.permissions.audit(10).unwrap();
        assert!(
            audit.iter().any(
                |entry| entry.action == "plugin.install" && entry.target == "plugin.web-search"
            )
        );
    }

    #[test]
    fn rejects_source_outside_registered_project() {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let project_root = dir.path().join("plugin-project");
        std::fs::create_dir_all(&project_root).unwrap();
        company
            .add_project(
                "插件开发",
                &project_root.to_string_lossy(),
                "",
                "",
                Priority::Normal,
            )
            .unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let mut permissions = CompanyPermissions::in_memory().unwrap();
        permissions
            .set_employee_level("operator", "GH-0001", 3)
            .unwrap();
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org: OrganizationPolicy::new(),
            workspace: CompanyWorkspace::new(dir.path()),
            message_depth: 0,
            session_events: None,
        };
        let tool = PluginInstallTool;
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let error = tool
            .execute(
                &mut ctx,
                &call,
                PluginInstallArgs {
                    workspace: project_root.to_string_lossy().into_owned(),
                    path: Some("../outside".into()),
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("..") || error.to_string().contains("escapes"));
    }
}
