//! Unified company asset inventory: software projects, installed skills and
//! content-addressed canvas resource assets.

use std::collections::HashMap;
use std::path::Path;

use graphite_company_model::{CompanyContent, MarkdownBlock};
use pg_employee::directory::compat::DirectoryCompany;
use serde::{Deserialize, Serialize};

use super::skill_store;
use super::workspace_store::CompanyWorkspace;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SoftwareAsset {
    pub project_id: String,
    pub name: String,
    pub root_path: String,
    pub default_branch: String,
    pub description: String,
    pub priority: String,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillAsset {
    pub skill_id: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    pub source_kind: String,
    pub source_uri: String,
    pub checksum: String,
    pub locally_modified: bool,
    pub resource_count: usize,
    pub document_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResourceAsset {
    pub canvas: String,
    pub hash: String,
    pub mime: String,
    pub size_bytes: usize,
    pub owner: String,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssetOverview {
    pub software: Vec<SoftwareAsset>,
    pub skills: Vec<SkillAsset>,
    pub resources: Vec<ResourceAsset>,
}

fn matches_query(query: Option<&str>, fields: &[&str]) -> bool {
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return true;
    };
    let haystack = fields.join(" ").to_lowercase();
    query
        .split_whitespace()
        .any(|term| haystack.contains(&term.to_lowercase()))
}

fn document_asset_owners(
    engine: &pg_model::CommandEngine,
    owners: &mut HashMap<String, (String, Option<String>)>,
) {
    for (_, node) in engine.document().nodes().iter() {
        let Ok(content) = CompanyContent::read(node) else {
            continue;
        };
        match content {
            CompanyContent::Skill(skill) => {
                for resource in &skill.resources {
                    owners.insert(
                        resource.asset_hash.clone(),
                        (
                            format!("skill:{}", skill.skill_id),
                            Some(resource.path.clone()),
                        ),
                    );
                }
                for block in &skill.document.body.blocks {
                    if let MarkdownBlock::Image { asset_hash, .. } = block {
                        owners
                            .entry(asset_hash.clone())
                            .or_insert_with(|| (format!("skill:{}", skill.skill_id), None));
                    }
                }
            }
            CompanyContent::Document(document) => {
                for block in &document.body.blocks {
                    if let MarkdownBlock::Image { asset_hash, .. } = block {
                        owners
                            .entry(asset_hash.clone())
                            .or_insert_with(|| (format!("document:{}", document.title), None));
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_canvas_resources(
    workspace: &CompanyWorkspace,
    canvas: &str,
    path: &Path,
    output: &mut Vec<ResourceAsset>,
) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let docs = match canvas {
        "company_skills" => workspace.open_skills(),
        _ => workspace.open_documents(),
    }
    .map_err(|error| error.to_string())?;
    let mut owners: HashMap<String, (String, Option<String>)> = HashMap::new();
    document_asset_owners(&docs.engine, &mut owners);
    let assets = docs.engine.document().assets();
    for hash in assets.hashes() {
        let mime = assets
            .mime_of(&hash)
            .unwrap_or("application/octet-stream")
            .to_owned();
        let size_bytes = assets.get_by_hash(&hash).map(<[u8]>::len).unwrap_or(0);
        let (owner, resource_path) = owners
            .get(&hash)
            .cloned()
            .unwrap_or_else(|| (canvas.to_owned(), None));
        output.push(ResourceAsset {
            canvas: canvas.to_owned(),
            hash,
            mime,
            size_bytes,
            owner,
            path: resource_path,
        });
    }
    Ok(())
}

/// Build the unified company asset inventory. `kind` filters to one of
/// `all`, `software`, `skill` or `resource`.
pub fn query_assets(
    config_root: &Path,
    kind: Option<&str>,
    query: Option<&str>,
) -> Result<AssetOverview, String> {
    let kind = kind
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .unwrap_or("all");
    if !matches!(kind, "all" | "software" | "skill" | "resource") {
        return Err(format!("不支持的资产类型：{kind}"));
    }
    let mut overview = AssetOverview::default();
    if matches!(kind, "all" | "software") {
        let company = DirectoryCompany::open_at(config_root)?;
        let projects = company.projects()?;
        for project in projects {
            if matches_query(
                query,
                &[
                    &project.project_id,
                    &project.name,
                    &project.root_path,
                    &project.description,
                    &project.status,
                ],
            ) {
                overview.software.push(SoftwareAsset {
                    project_id: project.project_id,
                    name: project.name,
                    root_path: project.root_path,
                    default_branch: project.default_branch,
                    description: project.description,
                    priority: project.priority.to_string(),
                    status: project.status,
                    created_at: project.created_at,
                });
            }
        }
        overview
            .software
            .sort_by(|left, right| left.project_id.cmp(&right.project_id));
    }
    if matches!(kind, "all" | "skill") {
        if let Err(error) = skill_store::ensure_profile_skills(config_root) {
            log::warn!(target: "company.skill", "repair profile skill documents failed: {error}");
        }
        for document in skill_store::list_skills(config_root).map_err(|error| error.to_string())? {
            let Some(skill) = &document.skill else {
                continue;
            };
            if matches_query(
                query,
                &[
                    &skill.skill_id,
                    &document.title,
                    &skill.description,
                    &skill.source_kind,
                ],
            ) {
                overview.skills.push(SkillAsset {
                    skill_id: skill.skill_id.clone(),
                    title: document.title.clone(),
                    description: skill.description.clone(),
                    version: skill.version.clone(),
                    enabled: skill.enabled,
                    source_kind: skill.source_kind.clone(),
                    source_uri: skill.source_uri.clone(),
                    checksum: skill.checksum.clone(),
                    locally_modified: skill.locally_modified,
                    resource_count: skill.resource_count,
                    document_id: document.document_id.to_string(),
                });
            }
        }
        overview
            .skills
            .sort_by(|left, right| left.skill_id.cmp(&right.skill_id));
    }
    if matches!(kind, "all" | "resource") {
        let workspace = CompanyWorkspace::new(config_root);
        let skills_path = workspace.skills_path().map_err(|error| error.to_string())?;
        collect_canvas_resources(
            &workspace,
            "company_skills",
            &skills_path,
            &mut overview.resources,
        )?;
        let documents_path = workspace
            .documents_path()
            .map_err(|error| error.to_string())?;
        collect_canvas_resources(
            &workspace,
            "company_documents",
            &documents_path,
            &mut overview.resources,
        )?;
        overview.resources.retain(|resource| {
            matches_query(
                query,
                &[
                    &resource.hash,
                    &resource.mime,
                    &resource.owner,
                    resource.path.as_deref().unwrap_or(""),
                ],
            )
        });
        overview.resources.sort_by(|left, right| {
            left.canvas
                .cmp(&right.canvas)
                .then(left.owner.cmp(&right.owner))
                .then(left.hash.cmp(&right.hash))
        });
    }
    Ok(overview)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_software_projects_skills_and_resources() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let _directory = pg_employee::directory::EmployeeDirectory::open_at(&config).unwrap();
        let company = DirectoryCompany::open_at(&config).unwrap();
        let project_root = dir.path().join("app-repo");
        std::fs::create_dir_all(&project_root).unwrap();
        company
            .add_project(
                "graphite-company",
                &project_root.to_string_lossy(),
                "",
                "公司应用",
                graphite_company_model::Priority::High,
            )
            .unwrap();
        let package = dir.path().join("skill");
        std::fs::create_dir_all(package.join("references")).unwrap();
        std::fs::write(
            package.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: 演示技能\n---\n\n# 演示技能\n\n正文",
        )
        .unwrap();
        std::fs::write(package.join("references/guide.md"), "guide").unwrap();
        super::super::skill_bundle::install_package(
            &config,
            "demo-skill",
            "local",
            "local-src",
            ".",
            &package,
        )
        .unwrap();
        let all = query_assets(&config, Some("all"), None).unwrap();
        assert_eq!(all.software.len(), 1);
        assert_eq!(all.software[0].name, "graphite-company");
        assert_eq!(all.software[0].priority, "high");
        assert_eq!(all.skills.len(), 1);
        assert_eq!(all.skills[0].skill_id, "demo-skill");
        assert_eq!(all.skills[0].resource_count, 1);
        assert_eq!(all.resources.len(), 1);
        assert_eq!(all.resources[0].owner, "skill:demo-skill");
        assert_eq!(
            all.resources[0].path.as_deref(),
            Some("references/guide.md")
        );
        let filtered = query_assets(&config, Some("software"), Some("demo")).unwrap();
        assert!(filtered.software.is_empty());
        assert!(filtered.skills.is_empty());
        assert!(filtered.resources.is_empty());
    }
}
