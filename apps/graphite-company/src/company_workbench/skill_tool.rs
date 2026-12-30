//! Read-only loader for an employee's skill documents.
//!
//! Context recall injects only a compact skill summary. The model calls this
//! tool when it needs the full Markdown instructions.

use graphite_company_model::EmployeeId;
use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_employee::directory::compat::DirectoryCompany;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const NAME: &str = "company.skill.load";

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillLoadArgs {
    #[schemars(description = "Skill id from the employee profile, such as rust-best-practices.")]
    pub skill_id: String,
}

pub struct SkillLoadTool;

impl Tool<CompanyPermissionContext> for SkillLoadTool {
    type Args = SkillLoadArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Load the full Markdown instructions for one of the calling employee's skills or an enabled global company skill by skill_id. Returns skill_document_id (a skills-canvas document id, not a company document id). Use when the compact skill catalog or user request needs the complete method.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::DOCUMENT_READ).ok()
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
        args: SkillLoadArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let skill_id = args.skill_id.trim();
        if skill_id.is_empty() {
            return Err(invalid("skill_id must be a non-empty string"));
        }
        execute(ctx, skill_id).map(ToolOutput::Json)
    }
}

fn execute(ctx: &CompanyPermissionContext, skill_id: &str) -> AgentResult<Value> {
    let company = DirectoryCompany::open_at(&ctx.workspace.config_root).map_err(tool_error)?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| tool_error(error.to_string()))?;
    let id = EmployeeId::parse(&ctx.actor).map_err(|error| invalid(error.to_string()))?;
    let node = snapshot
        .employee(&id)
        .ok_or_else(|| invalid(format!("unknown employee {}", ctx.actor)))?;
    let document = super::skill_store::read_skill(&ctx.workspace.config_root, skill_id)
        .map_err(tool_error)?
        .ok_or_else(|| invalid(format!("skill document not found: {skill_id}")))?;
    let global = document.skill.as_ref().is_some_and(|skill| skill.global);
    let assigned = node.profile.skills.iter().any(|item| item == skill_id);
    if !assigned && !global {
        return Err(invalid(format!(
            "skill {skill_id} is not assigned to {} and is not global",
            ctx.actor
        )));
    }
    if document.skill.as_ref().is_some_and(|skill| !skill.enabled) {
        return Err(invalid(format!("skill {skill_id} is disabled")));
    }
    let value = json!({
        "skill_id": skill_id,
        "title": document.title,
        "skill_document_id": document.document_id.to_string(),
        "description": document.skill.as_ref().map(|skill| skill.description.clone()).unwrap_or_default(),
        "source_kind": document.skill.as_ref().map(|skill| skill.source_kind.clone()).unwrap_or_default(),
        "checksum": document.skill.as_ref().map(|skill| skill.checksum.clone()).unwrap_or_default(),
        "markdown": document.markdown,
    });
    Ok(value)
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
    use crate::company_workbench::workspace_store::CompanyWorkspace;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::StaffEdit;

    #[test]
    fn skill_load_reads_full_markdown_only_for_assigned_skill() {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "甲".into(),
                direction: "测试".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: vec!["rust-best-practices".into()],
            })
            .unwrap();
        let document = crate::company_workbench::skill_store::ensure_skill(
            dir.path(),
            "rust-best-practices",
            Some("Rust 工程实践"),
        )
        .unwrap();
        let workspace = CompanyWorkspace::new(dir.path());
        let mut documents = workspace.open_skills().unwrap();
        documents
            .update(
                document.document_id,
                "# Rust 工程实践\n\n完整正文内容。",
                Some(document.version),
            )
            .unwrap();
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions: CompanyPermissions::in_memory().unwrap(),
            org: OrganizationPolicy::new(),
            workspace,
            session_events: None,
        };
        let tool = SkillLoadTool;
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let output = tool
            .execute(
                &mut ctx,
                &call,
                SkillLoadArgs {
                    skill_id: "rust-best-practices".into(),
                },
            )
            .unwrap()
            .render_text()
            .unwrap();
        assert!(output.contains("完整正文内容"));
        assert!(output.contains("Rust 工程实践"));
        assert!(
            tool.execute(
                &mut ctx,
                &call,
                SkillLoadArgs {
                    skill_id: "other".into()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn global_skill_is_loadable_without_profile_assignment() {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "员工".into(),
                direction: "测试".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        let document = crate::company_workbench::skill_store::ensure_skill(
            dir.path(),
            "global-guide",
            Some("全局指南"),
        )
        .unwrap();
        let workspace = CompanyWorkspace::new(dir.path());
        let mut documents = workspace.open_skills().unwrap();
        documents
            .update(
                document.document_id,
                "# 全局指南\n\n全局正文。",
                Some(document.version),
            )
            .unwrap();
        crate::company_workbench::skill_bundle::set_skill_global(dir.path(), "global-guide", true)
            .unwrap();
        let mut ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions: CompanyPermissions::in_memory().unwrap(),
            org: OrganizationPolicy::new(),
            workspace,
            session_events: None,
        };
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let output = SkillLoadTool
            .execute(
                &mut ctx,
                &call,
                SkillLoadArgs {
                    skill_id: "global-guide".into(),
                },
            )
            .unwrap()
            .render_text()
            .unwrap();
        assert!(output.contains("全局正文"));
    }
}
