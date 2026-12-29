//! Project node DTO and compatibility methods on `DirectoryCompany`.

use graphite_company_model::{Priority, ProjectId, ProjectNode};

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
    pub root_path: String,
    pub default_branch: String,
    pub description: String,
    pub priority: Priority,
    pub status: String,
    pub created_at: i64,
}

fn project_of(project: &ProjectNode) -> Project {
    Project {
        project_id: project.project_id.to_string(),
        name: project.name.clone(),
        root_path: project.root_path.clone(),
        default_branch: project.default_branch.clone(),
        description: project.description.clone(),
        priority: project.priority,
        status: project.status.as_str().to_owned(),
        created_at: project.created_at,
    }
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
        root_path: &str,
        default_branch: &str,
        description: &str,
        priority: Priority,
    ) -> Result<String, String> {
        let id = self
            .directory()
            .add_project(&crate::directory::ProjectEdit {
                name: name.to_owned(),
                root_path: root_path.to_owned(),
                default_branch: default_branch.to_owned(),
                description: description.to_owned(),
                priority,
            })
            .map_err(err)?;
        Ok(id.to_string())
    }

    pub fn update_project(
        &self,
        project_id: &str,
        name: &str,
        root_path: &str,
        default_branch: &str,
        description: &str,
        priority: Priority,
    ) -> Result<(), String> {
        let id = parse_project_id(project_id)?;
        self.directory()
            .update_project(
                &id,
                &crate::directory::ProjectEdit {
                    name: name.to_owned(),
                    root_path: root_path.to_owned(),
                    default_branch: default_branch.to_owned(),
                    description: description.to_owned(),
                    priority,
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
