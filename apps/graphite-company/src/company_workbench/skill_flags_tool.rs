//! Agent tools for company-wide (`global`) and always-injected (`always_load`)
//! skill flags.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;
use super::skill_bundle;

pub const SET_GLOBAL_NAME: &str = "company.skill.set_global";
pub const SET_ALWAYS_LOAD_NAME: &str = "company.skill.set_always_load";

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillGlobalArgs {
    pub skill_id: String,
    pub global: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillAlwaysLoadArgs {
    pub skill_id: String,
    pub always_load: bool,
}

pub struct SetSkillGlobalTool;
pub struct SetSkillAlwaysLoadTool;

fn tool_schema(field: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "skill_id": {"type": "string", "description": "Installed skill id."},
            field: {"type": "boolean", "description": "Enable or disable this flag."}
        },
        "required": ["skill_id", field],
        "additionalProperties": false
    })
}

impl Tool<CompanyPermissionContext> for SetSkillGlobalTool {
    type Args = SkillGlobalArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        SET_GLOBAL_NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Mark an installed skill as global: every active employee can see and load it without adding it to profile.skills. Disabled global skills are hidden. Requires company.skill.manage.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        tool_schema("global")
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::SKILL_MANAGE).ok()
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
        args: SkillGlobalArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let skill_id = args.skill_id.trim();
        if skill_id.is_empty() {
            return Err(invalid("skill_id must be a non-empty string"));
        }
        let root = &ctx.workspace.config_root;
        let document =
            skill_bundle::set_skill_global(root, skill_id, args.global).map_err(tool_error)?;
        audit(ctx, skill_id, "skill.global.set", &args.global.to_string());
        Ok(ToolOutput::json(json!({
            "skill_id": skill_id,
            "global": args.global,
            "skill_document_id": document.document_id.to_string(),
            "title": document.title,
        })))
    }
}

impl Tool<CompanyPermissionContext> for SetSkillAlwaysLoadTool {
    type Args = SkillAlwaysLoadArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        SET_ALWAYS_LOAD_NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Mark an installed skill as always-load: its full markdown is injected into every request of eligible employees (assigned, or all active employees when global), bypassing knowledge query matching. Requires company.skill.manage.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        tool_schema("always_load")
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::SKILL_MANAGE).ok()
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
        args: SkillAlwaysLoadArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let skill_id = args.skill_id.trim();
        if skill_id.is_empty() {
            return Err(invalid("skill_id must be a non-empty string"));
        }
        let root = &ctx.workspace.config_root;
        let document = skill_bundle::set_skill_always_load(root, skill_id, args.always_load)
            .map_err(tool_error)?;
        audit(
            ctx,
            skill_id,
            "skill.always_load.set",
            &args.always_load.to_string(),
        );
        Ok(ToolOutput::json(json!({
            "skill_id": skill_id,
            "always_load": args.always_load,
            "skill_document_id": document.document_id.to_string(),
            "title": document.title,
        })))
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

fn invalid(message: impl Into<String>) -> AgentError {
    AgentError::InvalidArguments(message.into())
}

fn tool_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::InvalidArguments(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::OrganizationPolicy;
    use crate::company_workbench::permissions::CompanyPermissions;
    use crate::company_workbench::skill_store;
    use crate::company_workbench::workspace_store::CompanyWorkspace;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::StaffEdit;

    fn setup() -> (tempfile::TempDir, CompanyPermissionContext) {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company =
            pg_employee::directory::compat::DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "总控".into(),
                direction: "总控".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        let snapshot = company.directory().snapshot().unwrap();
        let permissions = CompanyPermissions::in_memory().unwrap();
        let org = OrganizationPolicy::from_snapshot(&snapshot);
        let workspace = CompanyWorkspace::new(dir.path());
        (
            dir,
            CompanyPermissionContext {
                actor: "GH-0001".into(),
                permissions,
                org,
                workspace,
                session_events: None,
            },
        )
    }

    #[test]
    fn set_global_and_always_load_persist_flags() {
        let (dir, mut ctx) = setup();
        skill_store::ensure_skill(dir.path(), "demo-skill", Some("示例")).unwrap();
        let token = pg_agent_core::CancellationToken::default();
        let call_ctx = ToolCall::new("s", "c", &token);
        let global_args: SkillGlobalArgs =
            serde_json::from_value(json!({"skill_id":"demo-skill","global":true})).unwrap();
        let out = SetSkillGlobalTool
            .execute(&mut ctx, &call_ctx, global_args)
            .unwrap()
            .render_text()
            .unwrap();
        assert!(out.contains("\"global\":true"));
        let load_args: SkillAlwaysLoadArgs =
            serde_json::from_value(json!({"skill_id":"demo-skill","always_load":true})).unwrap();
        let out = SetSkillAlwaysLoadTool
            .execute(&mut ctx, &call_ctx, load_args)
            .unwrap()
            .render_text()
            .unwrap();
        assert!(out.contains("\"always_load\":true"));
        let document = skill_store::read_skill(dir.path(), "demo-skill")
            .unwrap()
            .unwrap();
        let skill = document.skill.unwrap();
        assert!(skill.global);
        assert!(skill.always_load);
    }
}
