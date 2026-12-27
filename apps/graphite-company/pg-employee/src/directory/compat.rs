//! GUI 与 CLI 共用的员工总览操作及返回类型。

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use super::project_compat::Project;
use graphite_company_model::{
    CompanyDepartment, CompanyRole, DepartmentRef, EmployeeId, EmployeeTagKind,
};
use serde::Serialize;

use super::queries::DirectoryCandidate;
use super::{DirectoryError, Employee, EmployeeDirectory, EmployeeEdit};
use crate::Model;
use crate::memory::Memory;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Department {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RoleInfo {
    pub id: String,
    pub title: String,
    pub department_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StaffEdit {
    pub name: String,
    pub direction: String,
    pub acting: Option<String>,
    pub manager_id: Option<String>,
    pub role_ids: Vec<String>,
    pub skills: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StaffInfo {
    pub employee_id: String,
    pub display_number: String,
    pub edit: StaffEdit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Organization {
    pub root: String,
    pub departments: Vec<Department>,
    pub roles: Vec<RoleInfo>,
    pub staff: Vec<StaffInfo>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Tag {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub evidence: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Profile {
    pub employee_id: String,
    pub display_number: String,
    pub name: String,
    pub direction: String,
    pub status: String,
    pub reports_to: String,
    pub department: Option<String>,
    pub acting: Option<String>,
    pub skills: Vec<String>,
    pub tags: Vec<Tag>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TagTarget {
    pub target_type: String,
    pub target_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TagUse {
    pub target: TagTarget,
    pub kind: String,
}

fn err(error: DirectoryError) -> String {
    error.to_string()
}

fn parse_id(value: &str) -> Result<EmployeeId, String> {
    EmployeeId::parse(value).map_err(|_| "工号须为 GH- 加四位数字".to_owned())
}

fn parse_kind(value: &str) -> Result<EmployeeTagKind, String> {
    match value {
        "identity" => Ok(EmployeeTagKind::Identity),
        "direction" => Ok(EmployeeTagKind::Direction),
        "verified" => Ok(EmployeeTagKind::Verified),
        "topic" => Ok(EmployeeTagKind::Topic),
        _ => Err("员工标签用途须为 identity、direction、verified 或 topic".into()),
    }
}

impl From<&StaffEdit> for EmployeeEdit {
    fn from(edit: &StaffEdit) -> Self {
        Self {
            name: edit.name.clone(),
            direction: edit.direction.clone(),
            acting: edit.acting.clone(),
            manager_id: edit
                .manager_id
                .as_deref()
                .and_then(|value| parse_id(value).ok()),
            role_ids: edit.role_ids.clone(),
            skills: edit.skills.clone(),
        }
    }
}

fn staff_edit(edit: &EmployeeEdit) -> StaffEdit {
    StaffEdit {
        name: edit.name.clone(),
        direction: edit.direction.clone(),
        acting: edit.acting.clone(),
        manager_id: edit.manager_id.as_ref().map(|id| id.to_string()),
        role_ids: edit.role_ids.clone(),
        skills: edit.skills.clone(),
    }
}

fn tag_of(tag: &super::DirectoryTag) -> Tag {
    Tag {
        id: tag.id,
        kind: tag.kind.clone(),
        name: tag.name.clone(),
        description: tag.description.clone(),
        evidence: tag.evidence.clone(),
    }
}

fn profile_of(candidate: DirectoryCandidate) -> Profile {
    Profile {
        employee_id: candidate.employee_id,
        display_number: candidate.display_number,
        name: candidate.name,
        direction: candidate.direction,
        status: candidate.status,
        reports_to: candidate.reports_to,
        department: candidate.department,
        acting: candidate.acting,
        skills: candidate.skills,
        tags: candidate.tags.iter().map(tag_of).collect(),
    }
}

fn memory_of(memory: super::DirectoryMemory) -> Memory {
    Memory {
        id: memory.id,
        employee_id: memory.employee_id,
        name: memory.name,
        project: memory.project,
        module: memory.module,
        summary: memory.summary,
        evidence: memory.evidence,
        status: memory.status,
        archived: memory.archived,
        created_at: memory.created_at,
        superseded_by: memory.superseded_by,
    }
}

/// 通过员工总览提供公司业务操作。
#[derive(Clone, Debug)]
pub struct DirectoryCompany {
    directory: EmployeeDirectory,
}

impl DirectoryCompany {
    pub fn open() -> Result<Self, String> {
        let directory = EmployeeDirectory::open().map_err(err)?;
        Ok(Self { directory })
    }

    pub fn open_at(config_root: &Path) -> Result<Self, String> {
        let directory = EmployeeDirectory::open_at(config_root).map_err(err)?;
        Ok(Self { directory })
    }

    pub fn from_directory(directory: EmployeeDirectory) -> Self {
        Self { directory }
    }

    pub fn directory(&self) -> &EmployeeDirectory {
        &self.directory
    }

    pub fn path(&self) -> PathBuf {
        self.directory.pointer_database().to_path_buf()
    }

    pub fn profiles(&self) -> Result<Vec<Profile>, String> {
        self.directory
            .profiles(None)
            .map(|rows| rows.into_iter().map(profile_of).collect())
            .map_err(err)
    }

    /// 个人精确查询：保留该员工的标签凭证。
    pub fn profile(&self, key: &str, by_name: bool) -> Result<Profile, String> {
        self.directory
            .profile(key, by_name)
            .map(profile_of)
            .map_err(err)
    }

    pub fn employees(&self) -> Result<Vec<Employee>, String> {
        let snapshot = self.directory.snapshot().map_err(err)?;
        let labels: std::collections::HashMap<String, String> = self
            .directory
            .profiles(None)
            .map_err(err)?
            .into_iter()
            .map(|candidate| (candidate.employee_id, candidate.reports_to))
            .collect();
        let mut people = Vec::new();
        for node in snapshot.visible_employees() {
            let id = node.employee_id.to_string();
            let (model, model_error) = match self
                .directory
                .avatar_bytes(&node.employee_id)
                .and_then(|bytes| {
                    Model::from_glb(&bytes, &id).map_err(super::DirectoryError::Invalid)
                }) {
                Ok(model) => (Some(Arc::new(model)), None),
                Err(error) => (None, Some(error.to_string())),
            };
            people.push(Employee {
                display_number: if node.profile.display_number.is_empty() {
                    id.clone()
                } else {
                    node.profile.display_number.clone()
                },
                department: node
                    .profile
                    .department
                    .as_ref()
                    .map(|department| department.name.clone())
                    .unwrap_or_else(|| "未分配".into()),
                title: node.profile.direction.clone(),
                status: match node.profile.status {
                    graphite_company_model::EmploymentStatus::Trial => "试用".into(),
                    _ => "正式".into(),
                },
                reports_to: labels
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| snapshot.meta.root.clone()),
                start_date: node.profile.start_date.clone().unwrap_or_default(),
                skill_ids: node.profile.skills.clone(),
                skills: node
                    .profile
                    .skills
                    .iter()
                    .map(|skill| {
                        snapshot
                            .meta
                            .skill_labels
                            .get(skill)
                            .and_then(|label| label.clone())
                            .unwrap_or_else(|| skill.clone())
                    })
                    .collect(),
                reviews: node.reviews.len(),
                position: snapshot.position_of(&node.employee_id),
                model,
                model_error,
                id,
                name: node.profile.name.clone(),
            });
        }
        Ok(people)
    }

    pub fn departments(&self) -> Result<Vec<String>, String> {
        self.directory.departments().map_err(err)
    }

    pub fn set_employee_position(&self, employee_id: &str, x: f64, y: f64) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        self.directory
            .set_employee_position(&id, x, y)
            .map(|_| ())
            .map_err(err)
    }

    pub fn set_department(
        &self,
        employee_id: &str,
        department: Option<&str>,
    ) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        let department = match department {
            None => None,
            Some(name) => {
                let snapshot = self.directory.snapshot().map_err(err)?;
                let found = snapshot
                    .meta
                    .departments
                    .iter()
                    .find(|item| item.name == name)
                    .map(|item| DepartmentRef {
                        id: item.id,
                        name: item.name.clone(),
                    });
                Some(found.ok_or("部门不存在，请使用部门列表中的完整名称或清空归属")?)
            }
        };
        self.directory
            .set_department(&id, department)
            .map(|_| ())
            .map_err(err)
    }

    pub fn organization(&self) -> Result<Organization, String> {
        let snapshot = self.directory.snapshot().map_err(err)?;
        let mut departments: Vec<Department> = snapshot
            .meta
            .departments
            .iter()
            .map(|item| Department {
                id: item.id,
                name: item.name.clone(),
                parent_id: item.parent_id,
            })
            .collect();
        departments.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        let mut roles: Vec<RoleInfo> = snapshot
            .meta
            .roles
            .iter()
            .map(|item| RoleInfo {
                id: item.id.clone(),
                title: item.title.clone(),
                department_id: item.department_id,
            })
            .collect();
        roles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Organization {
            root: snapshot.meta.root.clone(),
            departments,
            roles,
            staff: snapshot
                .visible_employees()
                .map(|node| StaffInfo {
                    employee_id: node.employee_id.to_string(),
                    display_number: if node.profile.display_number.is_empty() {
                        node.employee_id.to_string()
                    } else {
                        node.profile.display_number.clone()
                    },
                    edit: staff_edit(&EmployeeEdit::from_profile(&node.profile)),
                })
                .collect(),
        })
    }

    pub fn set_root_name(&self, name: &str) -> Result<(), String> {
        self.directory.set_root_name(name).map_err(err)
    }

    pub fn set_root_name_if_current(&self, expected: &str, name: &str) -> Result<(), String> {
        self.directory
            .set_root_name_if_current(expected, name)
            .map_err(err)
    }

    pub fn add_department(&self, name: &str, parent_id: Option<i64>) -> Result<i64, String> {
        self.directory.add_department(name, parent_id).map_err(err)
    }

    pub fn edit_department(
        &self,
        id: i64,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String> {
        self.directory
            .edit_department(id, name, parent_id)
            .map_err(err)
    }

    pub fn edit_department_if_current(
        &self,
        expected: &Department,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String> {
        self.directory
            .edit_department_if_current(
                &CompanyDepartment {
                    id: expected.id,
                    name: expected.name.clone(),
                    parent_id: expected.parent_id,
                },
                name,
                parent_id,
            )
            .map_err(err)
    }

    pub fn add_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String> {
        self.directory
            .add_role(id, title, department_id)
            .map_err(err)
    }

    pub fn edit_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String> {
        self.directory
            .edit_role(id, title, department_id)
            .map_err(err)
    }

    pub fn edit_role_if_current(
        &self,
        expected: &RoleInfo,
        title: &str,
        department_id: i64,
    ) -> Result<(), String> {
        self.directory
            .edit_role_if_current(
                &CompanyRole {
                    id: expected.id.clone(),
                    title: expected.title.clone(),
                    department_id: expected.department_id,
                },
                title,
                department_id,
            )
            .map_err(err)
    }

    pub fn add_trial(&self, edit: &StaffEdit) -> Result<String, String> {
        let converted: EmployeeEdit = edit.into();
        // manager 为非法工号时在目录校验前拒绝，避免静默丢弃。
        if edit.manager_id.is_some() && converted.manager_id.is_none() {
            return Err("工号须为 GH- 加四位数字".into());
        }
        self.directory
            .add_trial(&converted)
            .map(|id| id.to_string())
            .map_err(err)
    }

    pub fn edit_staff(&self, employee_id: &str, edit: &StaffEdit) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        let snapshot = self.directory.snapshot().map_err(err)?;
        let node = snapshot
            .visible_employees()
            .find(|node| node.employee_id == id)
            .ok_or_else(|| format!("试用库中没有在职员工 {id}"))?;
        let expected = EmployeeEdit::from_profile(&node.profile);
        self.directory
            .update_employee(&id, &expected, &edit.into())
            .map(|_| ())
            .map_err(err)
    }

    pub fn edit_staff_if_current(
        &self,
        employee_id: &str,
        expected: &StaffEdit,
        edit: &StaffEdit,
    ) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        let expected_edit = EmployeeEdit {
            name: expected.name.clone(),
            direction: expected.direction.clone(),
            acting: expected.acting.clone(),
            manager_id: expected.manager_id.as_deref().map(parse_id).transpose()?,
            role_ids: expected.role_ids.clone(),
            skills: expected.skills.clone(),
        };
        self.directory
            .update_employee(&id, &expected_edit, &edit.into())
            .map(|_| ())
            .map_err(err)
    }

    /// Soft-dismiss an active employee while retaining history and identity.
    pub fn dismiss_employee(&self, employee_id: &str) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        let binding = self.directory.employee_binding(&id).map_err(err)?;
        self.directory
            .dismiss_employee(&id, Some(binding.version))
            .map(|_| ())
            .map_err(err)
    }

    pub fn tags(&self) -> Result<Vec<Tag>, String> {
        self.directory
            .tags(None)
            .map(|rows| rows.iter().map(tag_of).collect())
            .map_err(err)
    }

    pub fn create_tag(&self, name: &str, description: &str) -> Result<i64, String> {
        self.directory.create_tag(name, description).map_err(err)
    }

    pub fn edit_tag(&self, id: i64, name: &str, description: &str) -> Result<(), String> {
        self.directory.edit_tag(id, name, description).map_err(err)
    }

    pub fn delete_tag(&self, id: i64) -> Result<(), String> {
        self.directory.delete_tag(id).map_err(err)
    }

    pub fn assign_tag(
        &self,
        employee_id: &str,
        kind: &str,
        name: &str,
        description: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        self.directory
            .assign_tag(&id, parse_kind(kind)?, name, description, evidence)
            .map_err(err)
    }

    pub fn link_employee_tag_if_current(
        &self,
        employee_id: &str,
        tag_id: i64,
        expected_name: &str,
        expected_description: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        self.directory
            .link_employee_tag_if_current(
                &id,
                tag_id,
                expected_name,
                expected_description,
                parse_kind(kind)?,
                evidence,
            )
            .map_err(err)
    }

    pub fn remove_tag(&self, employee_id: &str, tag_id: i64) -> Result<(), String> {
        let id = parse_id(employee_id)?;
        self.directory.remove_tag(&id, tag_id).map_err(err)
    }

    pub fn candidates(&self, tags: &[String]) -> Result<Vec<Profile>, String> {
        self.directory
            .candidates(tags)
            .map(|rows| rows.into_iter().map(profile_of).collect())
            .map_err(err)
    }

    pub fn register_target(&self, ty: &str, id: &str, title: &str) -> Result<(), String> {
        self.directory.register_target(ty, id, title).map_err(err)
    }

    pub fn tag_targets(
        &self,
        target_type: Option<&str>,
        query: &str,
    ) -> Result<Vec<TagTarget>, String> {
        self.directory
            .tag_targets(target_type, query)
            .map(|rows| {
                rows.into_iter()
                    .map(|row| TagTarget {
                        target_type: row.target_type,
                        target_id: row.target_id,
                        title: row.title,
                    })
                    .collect()
            })
            .map_err(err)
    }

    pub fn target_tags(&self, target_type: &str, target_id: &str) -> Result<Vec<Tag>, String> {
        self.directory
            .target_tags(target_type, target_id)
            .map(|rows| rows.iter().map(tag_of).collect())
            .map_err(err)
    }

    pub fn link_tag(
        &self,
        tag_id: i64,
        target_type: &str,
        target_id: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        self.directory
            .link_tag(tag_id, target_type, target_id, kind, evidence)
            .map_err(err)
    }

    pub fn unlink_tag(
        &self,
        tag_id: i64,
        target_type: &str,
        target_id: &str,
    ) -> Result<(), String> {
        self.directory
            .unlink_tag(tag_id, target_type, target_id)
            .map_err(err)
    }

    pub fn tag_uses(&self, id: i64) -> Result<Vec<TagUse>, String> {
        self.directory
            .tag_uses(id)
            .map(|rows| {
                rows.into_iter()
                    .map(|row| TagUse {
                        target: TagTarget {
                            target_type: row.target.target_type,
                            target_id: row.target.target_id,
                            title: row.target.title,
                        },
                        kind: row.kind,
                    })
                    .collect()
            })
            .map_err(err)
    }

    pub fn find_tagged(
        &self,
        tags: &[String],
        target_type: Option<&str>,
    ) -> Result<Vec<TagTarget>, String> {
        self.directory
            .find_tagged(tags, target_type)
            .map(|rows| {
                rows.into_iter()
                    .map(|row| TagTarget {
                        target_type: row.target_type,
                        target_id: row.target_id,
                        title: row.title,
                    })
                    .collect()
            })
            .map_err(err)
    }

    pub fn remember(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, String> {
        let id = parse_id(employee_id)?;
        self.directory
            .add_memory(&id, project, module, summary, evidence)
            .map_err(err)
    }

    pub fn find_memories(
        &self,
        employee: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        let id = employee.map(parse_id).transpose()?;
        let mut rows: Vec<Memory> = self
            .directory
            .find_memories(id.as_ref(), query, limit)
            .map(|rows| rows.into_iter().map(memory_of).collect())
            .map_err(err)?;
        if employee.is_none() {
            for row in &mut rows {
                row.evidence.clear();
            }
        }
        Ok(rows)
    }

    /// 按编号查单条完整记忆（含凭证）：先定位归属员工，再走个人范围查询。
    pub fn find_memory(&self, number: i64) -> Result<Memory, String> {
        let snapshot = self.directory.snapshot().map_err(err)?;
        let owner = snapshot
            .employees
            .iter()
            .find(|node| node.memories.iter().any(|memory| memory.id == number))
            .map(|node| node.employee_id.clone())
            .ok_or("找不到该编号的记忆")?;
        let query = format!("#{number}");
        self.directory
            .find_memories(Some(&owner), &query, 1)
            .map_err(err)?
            .into_iter()
            .map(memory_of)
            .find(|memory| memory.id == number)
            .ok_or_else(|| "找不到该编号的记忆".to_owned())
    }

    pub fn recall(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        let id = parse_id(employee_id)?;
        self.directory
            .recall(&id, project, module, query, limit)
            .map(|rows| rows.into_iter().map(memory_of).collect())
            .map_err(err)
    }

    pub fn verify_memory(&self, employee_id: &str, id: i64) -> Result<(), String> {
        self.directory
            .verify_memory(&parse_id(employee_id)?, id)
            .map_err(err)
    }

    pub fn set_memory_disabled(
        &self,
        employee_id: &str,
        id: i64,
        disabled: bool,
    ) -> Result<(), String> {
        self.directory
            .set_memory_disabled(&parse_id(employee_id)?, id, disabled)
            .map_err(err)
    }

    /// Record a memory operation in the shared company audit table.
    pub fn audit_memory(
        &self,
        actor: &str,
        target: &str,
        action: &str,
        capability: Option<&str>,
        detail: Option<&str>,
    ) -> Result<(), String> {
        crate::memory_audit::record_memory_audit(
            self.path().as_path(),
            actor,
            target,
            action,
            capability,
            detail,
        )
    }

    pub fn supersede_memory(
        &self,
        employee_id: &str,
        old_id: i64,
        new_id: i64,
    ) -> Result<(), String> {
        self.directory
            .supersede_memory(&parse_id(employee_id)?, old_id, new_id)
            .map_err(err)
    }

    pub fn forget_memory(&self, employee_id: &str, id: i64) -> Result<(), String> {
        self.directory
            .forget_memory(&parse_id(employee_id)?, id)
            .map_err(err)
    }

    pub fn archive_project(&self, project: &str) -> Result<usize, String> {
        self.directory.archive_project(project).map_err(err)
    }

    pub fn restore_project(&self, project: &str) -> Result<usize, String> {
        self.directory.restore_project(project).map_err(err)
    }

    pub fn purge_archived_project(&self, project: &str) -> Result<usize, String> {
        self.directory.purge_archived_project(project).map_err(err)
    }
}
