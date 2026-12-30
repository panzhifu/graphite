//! Default plugin-development workspace and skill bootstrap.
//!
//! Creates the dedicated plugin project (with the bundled examples and
//! authoring guide), registers it in the company overview, and makes sure the
//! default top-level agent has the `plugin-development` skill document.

use std::path::{Path, PathBuf};

use graphite_company_model::Priority;
use pg_employee::directory::compat::DirectoryCompany;

use super::permissions::DEFAULT_BOSS_ID;
use super::skill_store;
use super::workspace_store::CompanyWorkspace;
use pg_employee::directory::EmployeeDirectory;

pub const PLUGIN_SKILL_ID: &str = "plugin-development";
pub const PLUGIN_PROJECT_NAME: &str = "Graphite 插件开发";
const PLUGIN_PROJECT_DESCRIPTION: &str = "用于编写、测试和安装 Graphite WASM 插件的专用项目。";
const GUIDE: &str = include_str!("../../../../docs/runbooks/plugin-development.md");
const HELLO_MANIFEST: &str = include_str!("../../../../plugins/template/hello-tool/plugin.toml");
const HELLO_WAT: &str = include_str!("../../../../plugins/template/hello-tool/plugin.wat");
const HELLO_README: &str = include_str!("../../../../plugins/template/hello-tool/README.md");
const WEB_SEARCH_MANIFEST: &str = include_str!("../../../../plugins/web-search/plugin.toml");
const WEB_SEARCH_WAT: &str = include_str!("../../../../plugins/web-search/plugin.wat");
const WEB_SEARCH_README: &str = include_str!("../../../../plugins/web-search/README.md");

pub fn ensure_plugin_development(config_root: &Path) -> Result<(), String> {
    let _directory = EmployeeDirectory::open_at(config_root)
        .map_err(|error| format!("无法打开员工总览：{error}"))?;
    let company = DirectoryCompany::open_at(config_root)
        .map_err(|error| format!("无法打开公司目录：{error}"))?;
    let projects = company
        .projects()
        .map_err(|error| format!("无法列出项目：{error}"))?;
    let root = projects
        .iter()
        .find(|project| project.name == PLUGIN_PROJECT_NAME)
        .map(|project| PathBuf::from(&project.root_path))
        .unwrap_or_else(|| {
            projects
                .iter()
                .filter(|project| project.status == "active")
                .find_map(|project| {
                    Path::new(&project.root_path)
                        .parent()
                        .map(|parent| parent.join("graphite-plugins"))
                })
                .unwrap_or_else(|| config_root.join("plugin-dev").join("graphite-plugins"))
        });
    seed_project(&root)?;
    let registered = projects.iter().any(|project| {
        project.name == PLUGIN_PROJECT_NAME || same_path(Path::new(&project.root_path), &root)
    });
    if !registered {
        company
            .add_project(
                PLUGIN_PROJECT_NAME,
                &root.to_string_lossy(),
                "main",
                PLUGIN_PROJECT_DESCRIPTION,
                Priority::Normal,
            )
            .map_err(|error| format!("无法登记插件开发项目：{error}"))?;
    }
    ensure_skill(config_root, &company)?;
    Ok(())
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = left.canonicalize().unwrap_or_else(|_| left.to_path_buf());
    let right = right.canonicalize().unwrap_or_else(|_| right.to_path_buf());
    left == right
}

fn seed_project(root: &Path) -> Result<(), String> {
    let files: [(&str, &str); 8] = [
        ("README.md", GUIDE),
        (".gitignore", "target/\n"),
        ("plugins/hello-tool/plugin.toml", HELLO_MANIFEST),
        ("plugins/hello-tool/plugin.wat", HELLO_WAT),
        ("plugins/hello-tool/README.md", HELLO_README),
        ("plugins/web-search/plugin.toml", WEB_SEARCH_MANIFEST),
        ("plugins/web-search/plugin.wat", WEB_SEARCH_WAT),
        ("plugins/web-search/README.md", WEB_SEARCH_README),
    ];
    for (relative, content) in files {
        let path = root.join(relative);
        if path.exists() {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建插件项目目录：{error}"))?;
        }
        std::fs::write(&path, content)
            .map_err(|error| format!("无法写入插件项目文件 {}：{error}", path.display()))?;
    }
    Ok(())
}

fn ensure_skill(config_root: &Path, company: &DirectoryCompany) -> Result<(), String> {
    let document = skill_store::ensure_skill(config_root, PLUGIN_SKILL_ID, Some("插件开发指南"))
        .map_err(|error| format!("无法创建插件开发技能文档：{error}"))?;
    let workspace = CompanyWorkspace::new(config_root);
    let mut documents = if document.is_skill() {
        workspace.open_skills()
    } else {
        workspace.open_documents()
    }
    .map_err(|error| format!("无法打开公司文档：{error}"))?;
    let current = documents
        .read(document.document_id)
        .map_err(|error| format!("无法读取插件开发技能文档：{error}"))?;
    if current.markdown.trim().is_empty()
        || current.markdown.contains("待补充该 Skill 的方法与使用说明")
    {
        documents
            .update(document.document_id, GUIDE, Some(current.version))
            .map_err(|error| format!("无法更新插件开发技能文档：{error}"))?;
    }
    if let Ok(org) = company.organization()
        && let Some(staff) = org
            .staff
            .iter()
            .find(|staff| staff.employee_id == DEFAULT_BOSS_ID)
        && !staff
            .edit
            .skills
            .iter()
            .any(|skill| skill == PLUGIN_SKILL_ID)
    {
        let mut edit = staff.edit.clone();
        edit.skills.push(PLUGIN_SKILL_ID.to_owned());
        if let Err(error) = company.edit_staff(DEFAULT_BOSS_ID, &edit) {
            log::warn!(target: "company.plugin", "cannot assign plugin-development skill: {error}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::company_tools::ensure_default_boss;
    use crate::company_workbench::permissions::CompanyPermissions;

    #[test]
    fn seeds_project_skill_and_assigns_default_boss() {
        let dir = tempfile::tempdir().unwrap();
        ensure_default_boss(dir.path()).unwrap();
        ensure_plugin_development(dir.path()).unwrap();
        let root = dir.path().join("plugin-dev").join("graphite-plugins");
        assert!(root.join("README.md").is_file());
        assert!(root.join("plugins/hello-tool/plugin.toml").is_file());
        assert!(root.join("plugins/hello-tool/plugin.wat").is_file());
        assert!(root.join("plugins/web-search/plugin.toml").is_file());
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let projects = company.projects().unwrap();
        let project = projects
            .iter()
            .find(|project| project.name == PLUGIN_PROJECT_NAME)
            .expect("plugin project registered");
        assert_eq!(
            Path::new(&project.root_path).canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
        let org = company.organization().unwrap();
        let boss = org
            .staff
            .iter()
            .find(|staff| staff.employee_id == DEFAULT_BOSS_ID)
            .unwrap();
        assert!(
            boss.edit
                .skills
                .iter()
                .any(|skill| skill == PLUGIN_SKILL_ID)
        );
        let document_id = skill_store::document_id(dir.path(), PLUGIN_SKILL_ID)
            .unwrap()
            .expect("skill document");
        let workspace = CompanyWorkspace::new(dir.path());
        let document = workspace.open_skills().unwrap().read(document_id).unwrap();
        assert!(document.markdown.contains("company.plugin.install"));
        // Idempotent on second startup.
        ensure_plugin_development(dir.path()).unwrap();
        let projects = company.projects().unwrap();
        assert_eq!(
            projects
                .iter()
                .filter(|project| project.name == PLUGIN_PROJECT_NAME)
                .count(),
            1
        );
        let org = company.organization().unwrap();
        let boss = org
            .staff
            .iter()
            .find(|staff| staff.employee_id == DEFAULT_BOSS_ID)
            .unwrap();
        assert_eq!(
            boss.edit
                .skills
                .iter()
                .filter(|skill| skill.as_str() == PLUGIN_SKILL_ID)
                .count(),
            1
        );
        // The skill document is mapped and has a real permission level.
        let permissions =
            CompanyPermissions::open(&dir.path().join("agent-company/agent_company.db")).unwrap();
        assert_eq!(
            permissions.employee_level(DEFAULT_BOSS_ID).unwrap(),
            Some(3)
        );
    }
}
