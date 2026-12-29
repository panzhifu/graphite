//! Read-only loader for an employee's skill documents.
//!
//! Context recall injects only a compact skill summary. The model calls this
//! tool when it needs the full Markdown instructions.

use graphite_company_model::EmployeeId;
use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_employee::directory::compat::DirectoryCompany;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const NAME: &str = "company.skill.load";

pub struct SkillLoadTool;

impl Tool<CompanyPermissionContext> for SkillLoadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Load the full Markdown instructions for one of the calling employee's skills by skill_id. Use when the compact skill catalog or user request needs the complete method.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "skill_id": {"type": "string", "description": "Skill id from the employee profile, such as rust-best-practices."}
                },
                "required": ["skill_id"],
                "additionalProperties": false
            }),
            risk: ToolRisk::ReadOnly,
        }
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
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let skill_id = execute(ctx, object)?;
        Ok(skill_id)
    }
}

fn execute(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<String> {
    check_keys(object, &["skill_id"])?;
    let skill_id = required_str(object, "skill_id")?;
    let company = DirectoryCompany::open_at(&ctx.workspace.config_root).map_err(tool_error)?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| tool_error(error.to_string()))?;
    let id = EmployeeId::parse(&ctx.actor).map_err(|error| invalid(error.to_string()))?;
    let node = snapshot
        .employee(&id)
        .ok_or_else(|| invalid(format!("unknown employee {}", ctx.actor)))?;
    if !node.profile.skills.iter().any(|item| item == skill_id) {
        return Err(invalid(format!(
            "skill {skill_id} is not assigned to {}",
            ctx.actor
        )));
    }
    let document_id = super::skill_store::document_id(&ctx.workspace.config_root, skill_id)
        .map_err(tool_error)?
        .ok_or_else(|| invalid(format!("skill document not found: {skill_id}")))?;
    let document = ctx
        .workspace
        .open_documents()
        .and_then(|docs| docs.read(document_id))
        .map_err(tool_error)?;
    let value = json!({
        "skill_id": skill_id,
        "title": document.title,
        "document_id": document.document_id.to_string(),
        "markdown": document.markdown,
    });
    serde_json::to_string(&value).map_err(|error| invalid(format!("serialize result: {error}")))
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(format!("unknown argument {key}")));
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(format!("{key} must be a non-empty string")))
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
        let document = crate::company_workbench::skill_store::ensure_document(
            dir.path(),
            "rust-best-practices",
            Some("Rust 工程实践"),
        )
        .unwrap();
        let workspace = CompanyWorkspace::new(dir.path());
        let mut documents = workspace.open_documents().unwrap();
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
            message_depth: 0,
            session_events: None,
        };
        let tool = SkillLoadTool;
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let output = tool
            .execute(&mut ctx, &call, &json!({"skill_id": "rust-best-practices"}))
            .unwrap();
        assert!(output.contains("完整正文内容"));
        assert!(output.contains("Rust 工程实践"));
        assert!(
            tool.execute(&mut ctx, &call, &json!({"skill_id": "other"}))
                .is_err()
        );
    }
}
