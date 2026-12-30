use std::collections::{HashMap, HashSet};

use graphite_company_model::{CompanyMeta, CompanyRole, DepartmentNode, EmployeeId};

use super::EditSession;
use crate::directory::is_canvas_visible;
use crate::directory::validate::{
    field, next_id, validate_root_name, validate_slug, validate_tree,
};
use crate::directory::{DirectoryError, EmployeeDirectory, NodeBinding};

pub(crate) const ORG_CONFLICT: &str = "组织资料已更新，请刷新再试";

fn validate_department(
    departments: &[DepartmentNode],
    id: Option<i64>,
    name: &str,
    parent: Option<i64>,
) -> Result<(), String> {
    field(name, "部门名称", 128)?;
    if departments
        .iter()
        .any(|d| d.name == name && Some(d.id) != id)
    {
        return Err("部门名称已存在".into());
    }
    if let Some(parent) = parent {
        if !departments.iter().any(|d| d.id == parent) {
            return Err(format!("找不到部门编号 {parent}"));
        }
        if id == Some(parent) {
            return Err("部门不能是自己的上级".into());
        }
    }
    let mut parents: HashMap<i64, Option<i64>> =
        departments.iter().map(|d| (d.id, d.parent_id)).collect();
    if let Some(id) = id {
        if !departments.iter().any(|d| d.id == id) {
            return Err(format!("找不到部门编号 {id}"));
        }
        parents.insert(id, parent);
    } else if let Some(parent) = parent {
        parents.insert(0, Some(parent));
    }
    if parent.is_some() || id.is_some() {
        validate_tree(&parents, "部门")?;
    }
    Ok(())
}

fn validate_department_deletion(session: &EditSession, id: i64) -> Result<(), DirectoryError> {
    let Some(department) = session.department(id) else {
        return Err(DirectoryError::NotFound(format!("找不到部门编号 {id}")));
    };
    let label = department.name.clone();
    let children: Vec<_> = session
        .departments()
        .iter()
        .filter(|item| item.parent_id == Some(id))
        .map(|item| item.name.clone())
        .collect();
    if !children.is_empty() {
        let preview = children
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        return Err(DirectoryError::Invalid(format!(
            "部门「{label}」仍有 {} 个子部门（{preview}），请先移动或删除子部门",
            children.len()
        )));
    }
    let members: Vec<_> = session
        .employees()
        .iter()
        .filter(|employee| {
            employee
                .profile
                .department
                .as_ref()
                .is_some_and(|department| department.id == id)
        })
        .map(|employee| format!("{} {}", employee.employee_id, employee.profile.name))
        .collect();
    if !members.is_empty() {
        let preview = members
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        return Err(DirectoryError::Invalid(format!(
            "部门「{label}」仍有 {} 名员工（{preview}），请先调整或清空员工部门",
            members.len()
        )));
    }
    let role_ids: HashSet<&str> = department
        .roles
        .iter()
        .map(|role| role.id.as_str())
        .collect();
    if !role_ids.is_empty() {
        let users: Vec<_> = session
            .employees()
            .iter()
            .filter(|employee| {
                employee
                    .profile
                    .role_ids
                    .iter()
                    .any(|role| role_ids.contains(role.as_str()))
            })
            .map(|employee| format!("{} {}", employee.employee_id, employee.profile.name))
            .collect();
        if !users.is_empty() {
            let preview = users.iter().take(3).cloned().collect::<Vec<_>>().join("、");
            return Err(DirectoryError::Invalid(format!(
                "部门「{label}」的岗位仍被 {} 名员工（{preview}）引用，请先调整员工岗位",
                users.len()
            )));
        }
    }
    Ok(())
}

fn validate_role(
    departments: &[DepartmentNode],
    id: &str,
    title: &str,
    department_id: i64,
    existing: bool,
) -> Result<(), String> {
    validate_slug(id, "岗位")?;
    field(title, "岗位名称", 128)?;
    if !departments.iter().any(|d| d.id == department_id) {
        return Err(format!("找不到部门编号 {department_id}"));
    }
    if !existing
        && departments
            .iter()
            .any(|department| department.roles.iter().any(|r| r.id == id))
    {
        return Err("岗位编号已存在".into());
    }
    if departments.iter().any(|department| {
        department
            .roles
            .iter()
            .any(|role| role.department_id == department_id && role.title == title && role.id != id)
    }) {
        return Err("部门内已有同名岗位".into());
    }
    Ok(())
}

fn role_in_departments<'a>(
    departments: &'a [DepartmentNode],
    id: &str,
) -> Option<(&'a DepartmentNode, &'a CompanyRole)> {
    departments.iter().find_map(|department| {
        department
            .roles
            .iter()
            .find(|role| role.id == id)
            .map(|role| (department, role))
    })
}

impl EmployeeDirectory {
    pub fn set_root_name(&self, name: &str) -> Result<(), DirectoryError> {
        self.update_root(None, name)
    }

    /// expected 为打开编辑表单时的顶层名称。
    pub fn set_root_name_if_current(
        &self,
        expected: &str,
        name: &str,
    ) -> Result<(), DirectoryError> {
        self.update_root(Some(expected), name)
    }

    fn update_root(&self, expected: Option<&str>, name: &str) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        if let Some(expected) = expected
            && session.meta().root != expected
        {
            return Err(DirectoryError::Conflict(ORG_CONFLICT.into()));
        }
        validate_root_name(name).map_err(DirectoryError::Invalid)?;
        let mut meta = session.meta().clone();
        meta.root = name.to_owned();
        session.set_meta(meta)?;
        session.commit(self)
    }

    pub fn add_department(
        &self,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<i64, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        validate_department(session.departments(), None, name, parent_id)
            .map_err(DirectoryError::Invalid)?;
        let id = next_id(session.departments().iter().map(|d| &d.id))?;
        session.put_department(DepartmentNode::new(id, name, parent_id), None)?;
        session.commit(self)?;
        Ok(id)
    }

    pub fn edit_department(
        &self,
        id: i64,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), DirectoryError> {
        self.update_department(id, None, name, parent_id)
    }

    /// 只核对表单打开时的部门编号、名称与上级；其他分支变更不构成冲突。
    pub fn edit_department_if_current(
        &self,
        expected_id: i64,
        expected_name: &str,
        expected_parent_id: Option<i64>,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), DirectoryError> {
        self.update_department(
            expected_id,
            Some((expected_name, expected_parent_id)),
            name,
            parent_id,
        )
    }

    fn update_department(
        &self,
        id: i64,
        expected: Option<(&str, Option<i64>)>,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let current = session.department(id).cloned();
        if let Some((expected_name, expected_parent)) = expected {
            if current.as_ref().is_none_or(|department| {
                department.name != expected_name || department.parent_id != expected_parent
            }) {
                return Err(DirectoryError::Conflict(ORG_CONFLICT.into()));
            }
        } else if current.is_none() {
            return Err(DirectoryError::NotFound(format!("找不到部门编号 {id}")));
        }
        validate_department(session.departments(), Some(id), name, parent_id)
            .map_err(DirectoryError::Invalid)?;
        let mut node =
            current.ok_or_else(|| DirectoryError::NotFound(format!("找不到部门编号 {id}")))?;
        let renamed = node.name != name;
        node.name = name.to_owned();
        node.parent_id = parent_id;
        session.put_department(node, None)?;
        if renamed {
            let employees: Vec<_> = session
                .employees()
                .iter()
                .filter(|employee| {
                    employee
                        .profile
                        .department
                        .as_ref()
                        .is_some_and(|department| department.id == id)
                })
                .cloned()
                .collect();
            for mut employee in employees {
                if let Some(department) = employee.profile.department.as_mut() {
                    department.name = name.to_owned();
                }
                session.put_employee(employee, None)?;
            }
        }
        session.commit(self)
    }

    pub fn delete_department(&self, id: i64) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        validate_department_deletion(&session, id)?;
        session.remove_department(id, None)?;
        session.commit(self)
    }

    pub fn add_role(
        &self,
        id: &str,
        title: &str,
        department_id: i64,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        validate_role(session.departments(), id, title, department_id, false)
            .map_err(DirectoryError::Invalid)?;
        let mut node = session
            .department(department_id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到部门编号 {department_id}")))?;
        node.roles.push(CompanyRole {
            id: id.to_owned(),
            title: title.to_owned(),
            department_id,
        });
        session.put_department(node, None)?;
        session.commit(self)
    }

    pub fn edit_role(
        &self,
        id: &str,
        title: &str,
        department_id: i64,
    ) -> Result<(), DirectoryError> {
        self.update_role(id, None, title, department_id)
    }

    /// 同时核对岗位名称与所属部门编号，不检查无关岗位的变化。
    pub fn edit_role_if_current(
        &self,
        expected: &CompanyRole,
        title: &str,
        department_id: i64,
    ) -> Result<(), DirectoryError> {
        self.update_role(&expected.id, Some(expected), title, department_id)
    }

    fn update_role(
        &self,
        id: &str,
        expected: Option<&CompanyRole>,
        title: &str,
        department_id: i64,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let (old_department, current) = role_in_departments(session.departments(), id)
            .map(|(department, role)| (department.clone(), role.clone()))
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到岗位 {id}")))?;
        if let Some(expected) = expected
            && &current != expected
        {
            return Err(DirectoryError::Conflict(ORG_CONFLICT.into()));
        }
        validate_role(session.departments(), id, title, department_id, true)
            .map_err(DirectoryError::Invalid)?;
        let updated = CompanyRole {
            id: id.to_owned(),
            title: title.to_owned(),
            department_id,
        };
        if old_department.id == department_id {
            let mut node = old_department;
            if let Some(role) = node.roles.iter_mut().find(|role| role.id == id) {
                *role = updated;
            }
            session.put_department(node, None)?;
        } else {
            let mut old = old_department;
            old.roles.retain(|role| role.id != id);
            let mut new = session.department(department_id).cloned().ok_or_else(|| {
                DirectoryError::NotFound(format!("找不到部门编号 {department_id}"))
            })?;
            new.roles.push(updated);
            session.put_department(old, None)?;
            session.put_department(new, None)?;
        }
        session.commit(self)
    }

    pub fn set_department_supervisor(
        &self,
        department_id: i64,
        supervisor: Option<&str>,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .department(department_id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到部门编号 {department_id}")))?;
        let supervisor = match supervisor {
            None => None,
            Some(raw) => {
                let id = EmployeeId::parse(raw)
                    .map_err(|_| DirectoryError::Invalid("工号须为 GH- 加四位数字".into()))?;
                let present = session
                    .employee(&id)
                    .is_some_and(|employee| is_canvas_visible(employee.profile.status));
                if !present {
                    return Err(DirectoryError::Invalid(format!("找不到在职员工 {raw}")));
                }
                Some(id)
            }
        };
        node.supervisor_employee_id = supervisor;
        session.put_department(node, None)?;
        session.commit(self)
    }

    /// 整体更新公司元数据；提供 expected_version 时先由命令引擎核对节点版本。
    pub fn update_company_meta(
        &self,
        meta: &CompanyMeta,
        expected_version: Option<u64>,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let expected = expected_version.unwrap_or_else(|| session.current_meta_version());
        let binding = session.set_meta_at_version(meta.clone(), expected)?;
        session.commit(self)?;
        Ok(binding)
    }
}
