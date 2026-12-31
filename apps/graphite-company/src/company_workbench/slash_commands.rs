//! Unified slash-command catalog for company conversations.
//!
//! Static builtins reserve their names; dynamic skill commands are generated
//! per employee from enabled assigned/global skill documents. Explicit skill
//! invocations read the complete Markdown once and return a snapshot that the
//! chat layer stores as a normal session context event.

use std::collections::HashSet;
use std::path::Path;

use graphite_company_model::EmployeeId;
use pg_agent_core::SessionEvent;
use pg_employee::directory::compat::DirectoryCompany;
use pg_slash::{
    CommandGroup, CommandSource, SlashCatalog, SlashCommandKind, SlashCommandProvider,
    SlashCommandSpec,
};
use sha2::{Digest, Sha256};

/// `SessionEvent::CommandContext.command` value used for skill invocations.
pub const SKILL_COMMAND: &str = "skill";
/// Names reserved for future builtin slash commands; skills using them are
/// omitted from the direct slash menu.
const RESERVED_COMMAND_NAMES: &[&str] = &["new", "help", "skills", "compact"];

/// Resolved snapshot of one explicitly invoked skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPromptCommand {
    pub skill_id: String,
    pub title: String,
    pub locator: String,
    pub checksum: String,
    pub contents: String,
}

impl SkillPromptCommand {
    /// Generic session event persisted as normal conversation history.
    pub fn session_event(&self) -> SessionEvent {
        SessionEvent::CommandContext {
            command: SKILL_COMMAND.into(),
            target: self.skill_id.clone(),
            title: self.title.clone(),
            locator: self.locator.clone(),
            checksum: self.checksum.clone(),
            contents: self.contents.clone(),
        }
    }
}

struct SkillSlashProvider {
    skills: Vec<(String, String, String)>,
}

impl SlashCommandProvider for SkillSlashProvider {
    fn commands(&self) -> Vec<SlashCommandSpec> {
        let mut specs = Vec::new();
        for (skill_id, title, description) in &self.skills {
            if RESERVED_COMMAND_NAMES.contains(&skill_id.as_str()) {
                continue;
            }
            let title = if title.trim().is_empty() {
                skill_id.clone()
            } else {
                title.clone()
            };
            specs.push(
                SlashCommandSpec::new(
                    skill_id.clone(),
                    title,
                    description.clone(),
                    CommandGroup::Skill,
                    SlashCommandKind::Prompt,
                    CommandSource::Skill {
                        skill_id: skill_id.clone(),
                    },
                )
                .with_argument_hint("[任务说明]"),
            );
        }
        specs
    }
}

fn employee_context(root: &Path, employee_id: &str) -> Result<HashSet<String>, String> {
    let company = DirectoryCompany::open_at(root).map_err(|error| error.to_string())?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| error.to_string())?;
    let id = EmployeeId::parse(employee_id).map_err(|error| error.to_string())?;
    let node = snapshot
        .employee(&id)
        .ok_or_else(|| format!("unknown employee {employee_id}"))?;
    Ok(node.profile.skills.iter().cloned().collect())
}

fn eligible_skill_metadata(
    root: &Path,
    employee_id: &str,
) -> Result<Vec<(String, String, String)>, String> {
    let assigned = employee_context(root, employee_id)?;
    let documents = super::skill_store::list_skills(root).map_err(|error| error.to_string())?;
    let mut skills = Vec::new();
    for document in documents {
        let Some(skill) = document.skill.as_ref() else {
            continue;
        };
        if !skill.enabled {
            continue;
        }
        if !skill.global && !assigned.contains(&skill.skill_id) {
            continue;
        }
        if document.markdown.trim().is_empty() {
            continue;
        }
        let description = skill.description.trim().to_owned();
        let title = document.title.clone();
        skills.push((skill.skill_id.clone(), title, description));
    }
    skills.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(skills)
}

/// Build the slash-command catalog available to one employee.
pub fn company_slash_catalog(root: &Path, employee_id: &str) -> Result<SlashCatalog, String> {
    let skills = eligible_skill_metadata(root, employee_id)?;
    let provider = SkillSlashProvider { skills };
    let builtins: Vec<SlashCommandSpec> = Vec::new();
    Ok(SlashCatalog::from_providers(&[&builtins, &provider]))
}

/// Resolve one slash command spec to a full skill snapshot.
///
/// Re-validates eligibility against the current employee profile and skill
/// document so stale menus or manually typed commands cannot bypass access.
pub fn resolve_skill_command(
    root: &Path,
    employee_id: &str,
    spec: &SlashCommandSpec,
) -> Result<SkillPromptCommand, String> {
    let CommandSource::Skill { skill_id } = &spec.source else {
        return Err(format!("/{} 不是技能命令", spec.name));
    };
    let assigned = employee_context(root, employee_id)?;
    let document = super::skill_store::read_skill(root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能文档不存在：{skill_id}"))?;
    let Some(skill) = document.skill.as_ref() else {
        return Err(format!("技能文档无效：{skill_id}"));
    };
    if !skill.enabled {
        return Err(format!("技能已停用：{skill_id}"));
    }
    if !skill.global && !assigned.contains(skill_id) {
        return Err(format!(
            "技能 {skill_id} 未分配给 {employee_id}，且不是全局技能"
        ));
    }
    let markdown = document.markdown.trim().to_owned();
    if markdown.is_empty() {
        return Err(format!("技能 {skill_id} 正文为空"));
    }
    let checksum = if skill.checksum.trim().is_empty() {
        format!("{:x}", Sha256::digest(markdown.as_bytes()))
    } else {
        skill.checksum.clone()
    };
    let title = if document.title.trim().is_empty() {
        skill_id.clone()
    } else {
        document.title.clone()
    };
    Ok(SkillPromptCommand {
        skill_id: skill_id.clone(),
        title,
        locator: format!("skill://{skill_id}"),
        checksum,
        contents: markdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::skill_bundle;
    use crate::company_workbench::workspace_store::CompanyWorkspace;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::StaffEdit;
    use pg_slash::{SlashResolution, parse_slash_input};

    fn setup() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "总智能体".into(),
                direction: "总控".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company
            .add_trial(&StaffEdit {
                name: "Rust 员工".into(),
                direction: "开发".into(),
                acting: None,
                manager_id: Some("GH-0001".into()),
                role_ids: Vec::new(),
                skills: vec!["rust-best-practices".into()],
            })
            .unwrap();
        dir
    }

    fn install_skill(root: &Path, skill_id: &str, title: &str, markdown: &str) {
        let document =
            super::super::skill_store::ensure_skill(root, skill_id, Some(title)).unwrap();
        let workspace = CompanyWorkspace::new(root);
        let mut documents = workspace.open_skills().unwrap();
        documents
            .update(document.document_id, markdown, Some(document.version))
            .unwrap();
    }

    #[test]
    fn catalog_lists_only_enabled_assigned_or_global_skills() {
        let dir = setup();
        install_skill(
            dir.path(),
            "rust-best-practices",
            "Rust 工程实践",
            "# Rust 工程实践\n\n正文",
        );
        install_skill(dir.path(), "global-guide", "全局指南", "# 全局\n正文");
        install_skill(dir.path(), "disabled-skill", "停用技能", "# 停用\n正文");
        install_skill(dir.path(), "other-employee", "未分配技能", "# 未分配\n正文");
        skill_bundle::set_skill_global(dir.path(), "global-guide", true).unwrap();
        skill_bundle::set_skill_enabled(dir.path(), "disabled-skill", false).unwrap();

        let catalog = company_slash_catalog(dir.path(), "GH-0002").unwrap();
        let names: Vec<&str> = catalog
            .entries()
            .iter()
            .map(|spec| spec.name.as_str())
            .collect();
        assert_eq!(names, vec!["global-guide", "rust-best-practices"]);
        let rust = catalog
            .entries()
            .iter()
            .find(|spec| spec.name == "rust-best-practices")
            .unwrap();
        assert_eq!(rust.kind, SlashCommandKind::Prompt);
        assert_eq!(rust.title, "Rust 工程实践");
        let resolved = catalog.resolve(parse_slash_input("/rust-best-practices 检查这个 PR"));
        let SlashResolution::Resolved { spec, arguments } = resolved else {
            panic!("expected resolved skill command");
        };
        assert_eq!(arguments, "检查这个 PR");
        let snapshot = resolve_skill_command(dir.path(), "GH-0002", &spec).unwrap();
        assert_eq!(snapshot.skill_id, "rust-best-practices");
        assert_eq!(snapshot.title, "Rust 工程实践");
        assert_eq!(snapshot.locator, "skill://rust-best-practices");
        assert!(snapshot.contents.contains("# Rust 工程实践"));
        assert!(!snapshot.checksum.is_empty());
    }

    #[test]
    fn disabled_unassigned_and_reserved_skills_are_rejected() {
        let dir = setup();
        install_skill(
            dir.path(),
            "rust-best-practices",
            "Rust 工程实践",
            "# Rust 工程实践\n\n正文",
        );
        install_skill(dir.path(), "disabled-skill", "停用技能", "# 停用\n正文");
        install_skill(dir.path(), "other-employee", "未分配技能", "# 未分配\n正文");
        install_skill(dir.path(), "new", "保留名技能", "# 保留\n正文");
        skill_bundle::set_skill_enabled(dir.path(), "disabled-skill", false).unwrap();

        let catalog = company_slash_catalog(dir.path(), "GH-0002").unwrap();
        let names: Vec<&str> = catalog
            .entries()
            .iter()
            .map(|spec| spec.name.as_str())
            .collect();
        assert_eq!(names, vec!["rust-best-practices"]);

        let spec = SlashCommandSpec::new(
            "other-employee",
            "未分配技能",
            "",
            CommandGroup::Skill,
            SlashCommandKind::Prompt,
            CommandSource::Skill {
                skill_id: "other-employee".into(),
            },
        );
        let error = resolve_skill_command(dir.path(), "GH-0002", &spec).unwrap_err();
        assert!(error.contains("未分配"), "{error}");

        let spec = SlashCommandSpec::new(
            "rust-best-practices",
            "Rust 工程实践",
            "",
            CommandGroup::Skill,
            SlashCommandKind::Prompt,
            CommandSource::Skill {
                skill_id: "rust-best-practices".into(),
            },
        );
        assert!(resolve_skill_command(dir.path(), "GH-0002", &spec).is_ok());
        // Disabled after catalog construction must still be rejected at send time.
        skill_bundle::set_skill_enabled(dir.path(), "rust-best-practices", false).unwrap();
        let error = resolve_skill_command(dir.path(), "GH-0002", &spec).unwrap_err();
        assert!(error.contains("已停用"), "{error}");
    }

    #[test]
    fn session_event_uses_generic_command_context_snapshot() {
        let command = SkillPromptCommand {
            skill_id: "rust-best-practices".into(),
            title: "Rust 工程实践".into(),
            locator: "skill://rust-best-practices".into(),
            checksum: "abc123".into(),
            contents: "# Rust\n正文".into(),
        };
        let event = command.session_event();
        assert!(matches!(
            event,
            SessionEvent::CommandContext {
                ref command,
                ref target,
                ref title,
                ref locator,
                ref checksum,
                ref contents,
            } if command == "skill"
                && target == "rust-best-practices"
                && title == "Rust 工程实践"
                && locator == "skill://rust-best-practices"
                && checksum == "abc123"
                && contents.contains("# Rust")
        ));
    }
}
