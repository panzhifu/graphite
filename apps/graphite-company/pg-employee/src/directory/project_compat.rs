//! Project node DTO and compatibility methods on `DirectoryCompany`.

use graphite_company_model::{ProjectId, ProjectKind, ProjectNode};

use super::DirectoryError;
use super::compat::DirectoryCompany;
use serde::Serialize;

fn err(error: DirectoryError) -> String {
    error.to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Project {
    pub project_id: String,
    pub name: String,
    pub kind: String,
    pub root_path: String,
    pub default_branch: String,
    pub description: String,
    pub status: String,
    pub created_at: i64,
}

fn project_of(project: &ProjectNode) -> Project {
    Project {
        project_id: project.project_id.to_string(),
        name: project.name.clone(),
        kind: project.kind.as_str().to_owned(),
        root_path: project.root_path.clone(),
        default_branch: project.default_branch.clone(),
        description: project.description.clone(),
        status: project.status.as_str().to_owned(),
        created_at: project.created_at,
    }
}

fn parse_project_kind(value: &str) -> Result<ProjectKind, String> {
    ProjectKind::parse(value)
        .ok_or_else(|| "项目类型须为 git_repo、graphite_project 或 folder".to_owned())
}

fn parse_project_id(value: &str) -> Result<ProjectId, String> {
    ProjectId::parse(value.trim()).map_err(|_| "项目编号须为 PRJ- 加四位数字".to_owned())
}

impl DirectoryCompany {
    pub fn projects(&self) -> Result<Vec<Project>, String> {
        let snapshot = self.directory().snapshot().map_err(err)?;
        Ok(snapshot.projects.iter().map(project_of).collect())
    }

    pub fn project(&self, key: &str) -> Result<Project, String> {
        let snapshot = self.directory().snapshot().map_err(err)?;
        let key = key.trim();
        if let Ok(id) = ProjectId::parse(key) {
            return snapshot
                .project(&id)
                .map(project_of)
                .ok_or_else(|| format!("找不到项目 {id}"));
        }
        let mut matches = snapshot
            .projects
            .iter()
            .filter(|project| project.name == key);
        let first = matches.next().ok_or_else(|| format!("找不到项目 {key}"))?;
        if matches.next().is_some() {
            return Err("找到多个同名项目，请使用项目编号".into());
        }
        Ok(project_of(first))
    }

    pub fn add_project(
        &self,
        name: &str,
        kind: &str,
        root_path: &str,
        default_branch: &str,
        description: &str,
    ) -> Result<String, String> {
        let id = self
            .directory()
            .add_project(&crate::directory::ProjectEdit {
                name: name.to_owned(),
                kind: parse_project_kind(kind)?,
                root_path: root_path.to_owned(),
                default_branch: default_branch.to_owned(),
                description: description.to_owned(),
            })
            .map_err(err)?;
        Ok(id.to_string())
    }

    pub fn update_project(
        &self,
        project_id: &str,
        name: &str,
        kind: &str,
        root_path: &str,
        default_branch: &str,
        description: &str,
    ) -> Result<(), String> {
        let id = parse_project_id(project_id)?;
        self.directory()
            .update_project(
                &id,
                &crate::directory::ProjectEdit {
                    name: name.to_owned(),
                    kind: parse_project_kind(kind)?,
                    root_path: root_path.to_owned(),
                    default_branch: default_branch.to_owned(),
                    description: description.to_owned(),
                },
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn set_project_archived(&self, project_id: &str, archived: bool) -> Result<(), String> {
        let id = parse_project_id(project_id)?;
        self.directory()
            .set_project_archived(&id, archived)
            .map(|_| ())
            .map_err(err)
    }

    pub fn delete_project(&self, project_id: &str) -> Result<(), String> {
        let id = parse_project_id(project_id)?;
        self.directory().delete_project(&id).map_err(err)
    }
}
