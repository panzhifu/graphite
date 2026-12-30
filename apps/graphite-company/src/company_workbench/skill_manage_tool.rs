//! `company.skill.manage_own`: L3 self-service add / edit / delete for skills
//! assigned to the calling employee.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::{AppError, ErrorCode};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::{DEFAULT_LEVEL, LEVEL_BOSS, capabilities};
use super::skill_store::{self, SkillContentPatch};

pub const NAME: &str = "company.skill.manage_own";

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillManageOwnArgs {
    #[schemars(description = "add, edit or delete")]
    pub action: String,
    #[schemars(description = "Skill id, e.g. rust-best-practices.")]
    pub skill_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<u64>,
}

pub struct SkillManageOwnTool;

impl Tool<CompanyPermissionContext> for SkillManageOwnTool {
    type Args = SkillManageOwnArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Manage the calling employee's own skills (L3 only): action=add creates or assigns a skill, action=edit updates its markdown/title/description, action=delete removes it from your profile and deletes the skill document when no other employee uses it.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["add", "edit", "delete"],
                    "description": "add: create/assign a skill to yourself (requires markdown for new content); edit: update your skill's markdown/title/description; delete: remove the skill from your profile and delete the shared document when unused."
                },
                "skill_id": {
                    "type": "string",
                    "description": "Skill id, e.g. rust-best-practices."
                },
                "title": {"type": "string", "description": "Optional skill title for add/edit."},
                "description": {"type": "string", "description": "Optional skill description for add/edit."},
                "markdown": {"type": "string", "description": "Skill markdown body for add/edit."},
                "expected_version": {"type": "integer", "minimum": 0, "description": "Optional optimistic version guard for edit/delete."}
            },
            "required": ["action", "skill_id"],
            "additionalProperties": false
        })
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
        args: SkillManageOwnArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        execute(ctx, args).map(ToolOutput::json)
    }
}

fn execute(ctx: &mut CompanyPermissionContext, args: SkillManageOwnArgs) -> AgentResult<Value> {
    authorize(ctx)?;
    let skill_id = args.skill_id.trim();
    if !graphite_company_model::valid_skill_id(skill_id) {
        return Err(invalid(format!("无效的技能编号：{skill_id}")));
    }
    match args.action.trim() {
        "add" => add(ctx, skill_id, &args),
        "edit" => edit(ctx, skill_id, &args),
        "delete" => delete(ctx, skill_id),
        other => Err(invalid(format!(
            "unsupported action: {other}; valid actions: add, edit, delete"
        ))),
    }
}

fn authorize(ctx: &CompanyPermissionContext) -> AgentResult<()> {
    if ctx.actor == "operator" {
        return Ok(());
    }
    let caps = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(tool_error)?;
    if !caps.contains(capabilities::SKILL_MANAGE) {
        return Err(denied("缺少管理技能的能力 company.skill.manage"));
    }
    let level = ctx
        .permissions
        .employee_level(&ctx.actor)
        .map_err(tool_error)?
        .unwrap_or(DEFAULT_LEVEL);
    if level < LEVEL_BOSS {
        return Err(denied("只有 L3 总智能体可以管理自己的技能"));
    }
    Ok(())
}

fn open_company(ctx: &CompanyPermissionContext) -> AgentResult<DirectoryCompany> {
    ctx.workspace.data_dir().map_err(tool_error)?;
    DirectoryCompany::open_at(&ctx.workspace.config_root)
        .map_err(|error| tool_error(AppError::new(ErrorCode::StorageIoError, error)))
}

fn current_skills(ctx: &CompanyPermissionContext) -> AgentResult<Vec<String>> {
    let company = open_company(ctx)?;
    let profile = company.profile(&ctx.actor, false).map_err(tool_error)?;
    Ok(profile.skills)
}

fn update_self_skills(
    ctx: &CompanyPermissionContext,
    update: impl FnOnce(&mut Vec<String>),
) -> AgentResult<()> {
    let company = open_company(ctx)?;
    let org = company.organization().map_err(tool_error)?;
    let current = org
        .staff
        .into_iter()
        .find(|staff| staff.employee_id == ctx.actor)
        .map(|staff| staff.edit)
        .ok_or_else(|| invalid("操作者不是在职员工"))?;
    let expected = current.clone();
    let mut edit = current;
    update(&mut edit.skills);
    company
        .update_profile(&ctx.actor, &expected, &edit, None, None)
        .map_err(tool_error)?;
    Ok(())
}

fn add(
    ctx: &mut CompanyPermissionContext,
    skill_id: &str,
    args: &SkillManageOwnArgs,
) -> AgentResult<Value> {
    let skills = current_skills(ctx)?;
    if skills.iter().any(|skill| skill == skill_id) {
        return Err(invalid(format!("技能已分配给自己：{skill_id}")));
    }
    let markdown = args
        .markdown
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let existing =
        skill_store::read_skill(&ctx.workspace.config_root, skill_id).map_err(tool_error)?;
    let document = if let Some(doc) = existing {
        if let Some(markdown) = markdown {
            skill_store::edit_skill_content(
                &ctx.workspace.config_root,
                skill_id,
                SkillContentPatch {
                    title: args.title.clone(),
                    description: args.description.clone(),
                    markdown: Some(markdown.to_owned()),
                },
                None,
            )
            .map_err(tool_error)?
        } else {
            doc
        }
    } else {
        let markdown = markdown.ok_or_else(|| invalid("add 新技能时 markdown 必填"))?;
        let title = args.title.as_deref().unwrap_or(skill_id);
        let description = args.description.as_deref().unwrap_or_default();
        skill_store::create_local_skill(
            &ctx.workspace.config_root,
            skill_id,
            title,
            description,
            markdown,
        )
        .map_err(tool_error)?
    };
    update_self_skills(ctx, |skills| {
        if !skills.iter().any(|skill| skill == skill_id) {
            skills.push(skill_id.to_owned());
        }
    })?;
    audit(
        ctx,
        skill_id,
        "skill.add",
        Some(&format!("skill_document_id={}", document.document_id)),
    )?;
    Ok(json!({
        "action": "add",
        "skill_id": skill_id,
        "skill_document_id": document.document_id.to_string(),
        "title": document.title,
        "description": document.skill.as_ref().map(|skill| skill.description.clone()).unwrap_or_default(),
        "version": document.version,
        "markdown": document.markdown,
        "assigned": true,
    }))
}

fn edit(
    ctx: &mut CompanyPermissionContext,
    skill_id: &str,
    args: &SkillManageOwnArgs,
) -> AgentResult<Value> {
    let skills = current_skills(ctx)?;
    if !skills.iter().any(|skill| skill == skill_id) {
        return Err(denied(format!("技能未分配给自己：{skill_id}")));
    }
    if args.title.is_none() && args.description.is_none() && args.markdown.is_none() {
        return Err(invalid("至少需要提供 title、description 或 markdown 之一"));
    }
    let markdown = match args.markdown.as_deref() {
        Some(value) if value.trim().is_empty() => {
            return Err(invalid("markdown 不能为空"));
        }
        Some(value) => Some(value.to_owned()),
        None => None,
    };
    if skill_store::read_skill(&ctx.workspace.config_root, skill_id)
        .map_err(tool_error)?
        .is_none()
    {
        skill_store::ensure_skill(&ctx.workspace.config_root, skill_id, args.title.as_deref())
            .map_err(tool_error)?;
    }
    let document = skill_store::edit_skill_content(
        &ctx.workspace.config_root,
        skill_id,
        SkillContentPatch {
            title: args.title.clone(),
            description: args.description.clone(),
            markdown,
        },
        args.expected_version,
    )
    .map_err(tool_error)?;
    audit(
        ctx,
        skill_id,
        "skill.edit",
        Some(&format!("skill_document_id={}", document.document_id)),
    )?;
    Ok(json!({
        "action": "edit",
        "skill_id": skill_id,
        "skill_document_id": document.document_id.to_string(),
        "title": document.title,
        "description": document.skill.as_ref().map(|skill| skill.description.clone()).unwrap_or_default(),
        "version": document.version,
        "markdown": document.markdown,
    }))
}

fn delete(ctx: &mut CompanyPermissionContext, skill_id: &str) -> AgentResult<Value> {
    let skills = current_skills(ctx)?;
    if !skills.iter().any(|skill| skill == skill_id) {
        return Err(denied(format!("技能未分配给自己：{skill_id}")));
    }
    update_self_skills(ctx, |skills| {
        skills.retain(|skill| skill != skill_id);
    })?;
    let remaining: Vec<String> =
        skill_store::skill_assigned_employees(&ctx.workspace.config_root, skill_id)
            .map_err(tool_error)?
            .into_iter()
            .filter(|employee| employee != &ctx.actor)
            .collect();
    let document_deleted = if remaining.is_empty() {
        skill_store::delete_skill(&ctx.workspace.config_root, skill_id).map_err(tool_error)?
    } else {
        false
    };
    audit(
        ctx,
        skill_id,
        "skill.delete",
        Some(&format!(
            "removed_from_profile=true document_deleted={document_deleted} remaining={}",
            remaining.len()
        )),
    )?;
    Ok(json!({
        "action": "delete",
        "skill_id": skill_id,
        "removed_from_profile": true,
        "document_deleted": document_deleted,
        "remaining_assignments": remaining.len(),
    }))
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
            Some(capabilities::SKILL_MANAGE),
            detail,
        )
        .map_err(tool_error)
}

fn invalid(message: impl Into<String>) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {}", message.into()))
}

fn denied(message: impl Into<String>) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: message.into(),
    }
}

fn tool_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::{OrganizationPolicy, set_employee_level};
    use crate::company_workbench::permissions::{
        CompanyPermissions, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE,
    };
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::StaffEdit;

    fn setup() -> (
        tempfile::TempDir,
        CompanyPermissionContext,
        SkillManageOwnTool,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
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
        company
            .add_trial(&StaffEdit {
                name: "部门".into(),
                direction: "研发".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        let snapshot = company.directory().snapshot().unwrap();
        let mut permissions = CompanyPermissions::in_memory().unwrap();
        let org = OrganizationPolicy::from_snapshot(&snapshot);
        set_employee_level(&mut permissions, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap();
        set_employee_level(
            &mut permissions,
            &org,
            "operator",
            "GH-0002",
            LEVEL_DEPARTMENT_HEAD,
        )
        .unwrap();
        let workspace =
            crate::company_workbench::workspace_store::CompanyWorkspace::new(dir.path());
        let ctx = CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org,
            workspace,
            message_depth: 0,
            session_events: None,
        };
        (dir, ctx, SkillManageOwnTool)
    }

    fn call(ctx: &mut CompanyPermissionContext, args: Value) -> AgentResult<Value> {
        let tool = SkillManageOwnTool;
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let parsed = tool.parse_args(args)?;
        let output = tool.execute(ctx, &call, parsed)?;
        let text = output.render_text().unwrap();
        Ok(serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn l3_adds_edits_and_deletes_own_skill() {
        let (_dir, mut ctx, _) = setup();
        let added = call(
            &mut ctx,
            json!({
                "action": "add",
                "skill_id": "l3-self-tuning",
                "title": "L3 优化指南",
                "description": "总控自我优化",
                "markdown": "# L3 优化指南\n\n初始版本"
            }),
        )
        .unwrap();
        assert_eq!(added["action"], "add");
        let doc_id = added["skill_document_id"].as_str().unwrap().to_owned();
        let skills = skill_store::read_skill(&ctx.workspace.config_root, "l3-self-tuning")
            .unwrap()
            .unwrap();
        assert!(skills.markdown.contains("初始版本"));
        let loaded = super::super::skill_tool::SkillLoadTool;
        let token = pg_agent_core::CancellationToken::default();
        let tool_call = ToolCall::new("s", "c", &token);
        let output = loaded
            .execute(
                &mut ctx,
                &tool_call,
                super::super::skill_tool::SkillLoadArgs {
                    skill_id: "l3-self-tuning".into(),
                },
            )
            .unwrap()
            .render_text()
            .unwrap();
        assert!(output.contains("初始版本"));

        let version = added["version"].as_u64();
        let edited = call(
            &mut ctx,
            json!({
                "action": "edit",
                "skill_id": "l3-self-tuning",
                "markdown": "# L3 优化指南\n\n第二版内容",
                "expected_version": version
            }),
        )
        .unwrap();
        assert_eq!(edited["action"], "edit");
        assert!(edited["markdown"].as_str().unwrap().contains("第二版内容"));
        let stale = call(
            &mut ctx,
            json!({
                "action": "edit",
                "skill_id": "l3-self-tuning",
                "markdown": "# 第三版",
                "expected_version": version
            }),
        );
        assert!(stale.is_err());

        let deleted = call(
            &mut ctx,
            json!({"action": "delete", "skill_id": "l3-self-tuning"}),
        )
        .unwrap();
        assert_eq!(deleted["removed_from_profile"], true);
        assert_eq!(deleted["document_deleted"], true);
        let profile = DirectoryCompany::open_at(&ctx.workspace.config_root)
            .unwrap()
            .profile("GH-0001", false)
            .unwrap();
        assert!(!profile.skills.iter().any(|skill| skill == "l3-self-tuning"));
        let _ = doc_id;
    }

    #[test]
    fn l1_l2_cannot_manage_own_skill_and_shared_skill_is_kept() {
        let (_dir, mut ctx, _) = setup();
        // Give the L3 a skill, then let an L2 employee reference the same skill.
        call(
            &mut ctx,
            json!({
                "action": "add",
                "skill_id": "shared-skill",
                "markdown": "# shared\n\ncontent"
            }),
        )
        .unwrap();
        let company = DirectoryCompany::open_at(&ctx.workspace.config_root).unwrap();
        let org = company.organization().unwrap();
        let current = org
            .staff
            .into_iter()
            .find(|staff| staff.employee_id == "GH-0002")
            .unwrap()
            .edit;
        let expected = current.clone();
        let mut edit = current;
        edit.skills.push("shared-skill".into());
        company
            .update_profile("GH-0002", &expected, &edit, None, None)
            .unwrap();

        // L2 lacks SKILL_MANAGE and is rejected.
        ctx.actor = "GH-0002".into();
        ctx.permissions
            .set_employee_level("operator", "GH-0002", LEVEL_EMPLOYEE)
            .unwrap();
        let denied = call(
            &mut ctx,
            json!({
                "action": "edit",
                "skill_id": "shared-skill",
                "markdown": "# hack"
            }),
        );
        assert!(denied.is_err());

        // L3 delete removes its own assignment but keeps the shared document.
        ctx.actor = "GH-0001".into();
        let deleted = call(
            &mut ctx,
            json!({"action": "delete", "skill_id": "shared-skill"}),
        )
        .unwrap();
        assert_eq!(deleted["document_deleted"], false);
        assert_eq!(deleted["remaining_assignments"], 1);
        assert!(
            skill_store::read_skill(&ctx.workspace.config_root, "shared-skill")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn edit_unassigned_skill_is_rejected() {
        let (_dir, mut ctx, _) = setup();
        let result = call(
            &mut ctx,
            json!({
                "action": "edit",
                "skill_id": "not-mine",
                "markdown": "# x"
            }),
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("未分配给自己"));
    }
}
