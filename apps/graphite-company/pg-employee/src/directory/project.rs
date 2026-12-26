//! Project node management on the company overview canvas.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use graphite_company_model::{ProjectId, ProjectKind, ProjectNode, ProjectStatus};

use super::edit::EditSession;
use super::validate::field;
use super::{DirectoryError, EmployeeDirectory, NodeBinding};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectEdit {
    pub name: String,
    pub kind: ProjectKind,
    pub root_path: String,
    pub default_branch: String,
    pub description: String,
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

fn detected_branch(root: &Path) -> Result<String, String> {
    let output = Command::new("git")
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
    match edit.kind {
        ProjectKind::GitRepo => {
            if !canonical.join(".git").exists() {
                return Err("所选目录不是 Git 仓库（缺少 .git）".into());
            }
            if branch.is_empty() {
                branch = detected_branch(&canonical)?;
            }
        }
        ProjectKind::GraphiteProject => {
            if !canonical.join("project.json").is_file() || !canonical.join("canvases").is_dir() {
                return Err("所选目录不是 Graphite 项目（需要 project.json 和 canvases/）".into());
            }
            branch.clear();
        }
        ProjectKind::Folder => {
            branch.clear();
        }
    }
    Ok((name, root_path, branch, description))
}

fn unique_project_id(session: &EditSession) -> Result<ProjectId, DirectoryError> {
    let used: HashSet<&ProjectId> = session.projects().iter().map(|p| &p.project_id).collect();
    (1..=9999u32)
        .map(|n| format!("PRJ-{n:04}"))
        .filter_map(|text| ProjectId::parse(&text).ok())
        .find(|candidate| !used.contains(candidate))
        .ok_or_else(|| DirectoryError::Invalid("四位项目编号已用尽".into()))
}

fn check_unique(
    session: &EditSession,
    self_id: Option<&ProjectId>,
    name: &str,
    root_path: &str,
) -> Result<(), DirectoryError> {
    for project in session.projects() {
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
        let mut session = EditSession::begin(self)?;
        check_unique(&session, None, &name, &root_path)?;
        let id = unique_project_id(&session)?;
        let node = ProjectNode::new(
            id.clone(),
            name,
            edit.kind,
            root_path,
            default_branch,
            description,
            now_secs(),
        );
        session.put_project(node, None)?;
        session.commit(self)?;
        Ok(id)
    }

    pub fn update_project(
        &self,
        id: &ProjectId,
        edit: &ProjectEdit,
    ) -> Result<NodeBinding, DirectoryError> {
        let (name, root_path, default_branch, description) =
            normalize_edit(edit).map_err(DirectoryError::Invalid)?;
        let mut session = EditSession::begin(self)?;
        let current = session
            .project(id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到项目节点 {id}")))?;
        check_unique(&session, Some(id), &name, &root_path)?;
        let node = ProjectNode {
            name,
            kind: edit.kind,
            root_path,
            default_branch,
            description,
            ..current
        };
        let binding = session.put_project(node, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    pub fn set_project_archived(
        &self,
        id: &ProjectId,
        archived: bool,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let current = session
            .project(id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到项目节点 {id}")))?;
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
        let binding = session.put_project(node, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    pub fn delete_project(&self, id: &ProjectId) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        session.remove_project(id, None)?;
        session.commit(self)
    }
}
