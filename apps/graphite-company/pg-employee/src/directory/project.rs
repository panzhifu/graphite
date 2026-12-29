//! Project node management on independent project canvases.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use graphite_company_model::{Priority, ProjectId, ProjectNode, ProjectStatus};

use super::project_store::ProjectCanvasStore;
use super::validate::field;
use super::{DirectoryError, EmployeeDirectory, NodeBinding};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectEdit {
    pub name: String,
    pub root_path: String,
    pub default_branch: String,
    pub description: String,
    pub priority: Priority,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn validate_branch(branch: &str) -> Result<(), String> {
    if branch.is_empty() {
        return Ok(());
    }
    if branch.chars().any(char::is_whitespace)
        || branch.chars().any(char::is_control)
        || branch.len() > 128
    {
        return Err("默认分支须为不超过 128 字的单行文本".into());
    }
    Ok(())
}

fn git_command() -> Command {
    let command = Command::new("git");
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = command;
        command.creation_flags(CREATE_NO_WINDOW);
        command
    };
    command
}

fn detected_branch(root: &Path) -> Result<String, String> {
    let output = git_command()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .map_err(|error| format!("无法执行 git：{error}"))?;
    if !output.status.success() {
        return Err("无法识别 Git 仓库的当前分支".into());
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if branch.is_empty() || branch == "HEAD" {
        return Err("Git 仓库处于 detached HEAD，请先切换到分支".into());
    }
    Ok(branch)
}

fn normalize_edit(edit: &ProjectEdit) -> Result<(String, String, String, String), String> {
    let name = edit.name.trim().to_owned();
    field(&name, "项目名称", 128)?;
    let description = edit.description.trim().to_owned();
    if description
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
        || description.chars().count() > 1024
    {
        return Err("项目说明须为不超过 1024 字的文本".into());
    }
    let raw_path = edit.root_path.trim();
    if raw_path.is_empty() || raw_path.chars().any(char::is_control) {
        return Err("项目路径不能为空且不能包含控制字符".into());
    }
    let path = PathBuf::from(raw_path);
    if !path.is_absolute() {
        return Err("项目路径必须是绝对路径".into());
    }
    if !path.is_dir() {
        return Err(format!("项目目录不存在：{}", path.display()));
    }
    let canonical =
        std::fs::canonicalize(&path).map_err(|error| format!("无法解析项目目录：{error}"))?;
    let root_path = canonical.to_string_lossy().into_owned();
    if root_path.chars().count() > 4096 {
        return Err("项目路径过长".into());
    }
    let mut branch = edit.default_branch.trim().to_owned();
    validate_branch(&branch)?;
    if canonical.join(".git").exists() {
        if branch.is_empty() {
            branch = detected_branch(&canonical)?;
        }
    } else {
        branch.clear();
    }
    Ok((name, root_path, branch, description))
}

fn unique_project_id(projects: &[ProjectNode]) -> Result<ProjectId, DirectoryError> {
    let used: HashSet<&ProjectId> = projects.iter().map(|p| &p.project_id).collect();
    (1..=9999u32)
        .map(|n| format!("PRJ-{n:04}"))
        .filter_map(|text| ProjectId::parse(&text).ok())
        .find(|candidate| !used.contains(candidate))
        .ok_or_else(|| DirectoryError::Invalid("四位项目编号已用尽".into()))
}

fn check_unique(
    projects: &[ProjectNode],
    self_id: Option<&ProjectId>,
    name: &str,
    root_path: &str,
) -> Result<(), DirectoryError> {
    for project in projects {
        if Some(&project.project_id) == self_id {
            continue;
        }
        if project.name == name {
            return Err(DirectoryError::Duplicate(format!("项目名称已存在：{name}")));
        }
        if project.root_path == root_path {
            return Err(DirectoryError::Duplicate(format!(
                "该目录已登记为项目：{root_path}"
            )));
        }
    }
    Ok(())
}

impl EmployeeDirectory {
    pub fn add_project(&self, edit: &ProjectEdit) -> Result<ProjectId, DirectoryError> {
        let (name, root_path, default_branch, description) =
            normalize_edit(edit).map_err(DirectoryError::Invalid)?;
        let projects = ProjectCanvasStore::new(self.config_root()).list()?;
        check_unique(&projects, None, &name, &root_path)?;
        let id = unique_project_id(&projects)?;
        let node = ProjectNode::new(
            id.clone(),
            name,
            root_path,
            default_branch,
            description,
            now_secs(),
        )
        .with_priority(edit.priority);
        ProjectCanvasStore::new(self.config_root()).insert(node)?;
        Ok(id)
    }

    pub fn update_project(
        &self,
        id: &ProjectId,
        edit: &ProjectEdit,
    ) -> Result<NodeBinding, DirectoryError> {
        let (name, root_path, default_branch, description) =
            normalize_edit(edit).map_err(DirectoryError::Invalid)?;
        let store = ProjectCanvasStore::new(self.config_root());
        let canvas_projects = store.list()?;
        let projects = self.snapshot()?.projects;
        let current = projects
            .iter()
            .find(|project| &project.project_id == id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到项目节点 {id}")))?;
        check_unique(&projects, Some(id), &name, &root_path)?;
        let node = ProjectNode {
            name,
            root_path,
            default_branch,
            description,
            priority: edit.priority,
            ..current
        };
        if canvas_projects
            .iter()
            .any(|project| &project.project_id == id)
        {
            store.update(node)
        } else {
            store.insert(node)
        }
    }

    pub fn set_project_archived(
        &self,
        id: &ProjectId,
        archived: bool,
    ) -> Result<NodeBinding, DirectoryError> {
        let store = ProjectCanvasStore::new(self.config_root());
        let canvas_projects = store.list()?;
        let current = if canvas_projects
            .iter()
            .any(|project| &project.project_id == id)
        {
            store.get(id)?
        } else {
            self.snapshot()?
                .projects
                .into_iter()
                .find(|project| &project.project_id == id)
                .ok_or_else(|| DirectoryError::NotFound(format!("找不到项目节点 {id}")))?
        };
        let status = if archived {
            ProjectStatus::Archived
        } else {
            ProjectStatus::Active
        };
        if current.status == status {
            return Err(DirectoryError::Invalid(if archived {
                "项目已归档".into()
            } else {
                "项目未归档".into()
            }));
        }
        let node = ProjectNode { status, ..current };
        if canvas_projects
            .iter()
            .any(|project| &project.project_id == id)
        {
            store.update(node)
        } else {
            store.insert(node)
        }
    }

    pub fn delete_project(&self, id: &ProjectId) -> Result<(), DirectoryError> {
        ProjectCanvasStore::new(self.config_root()).delete(id)
    }
}
