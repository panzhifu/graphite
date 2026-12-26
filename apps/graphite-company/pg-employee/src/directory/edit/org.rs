use std::collections::HashMap;

use graphite_company_model::{CompanyDepartment, CompanyMeta, CompanyRole};

use super::EditSession;
use crate::directory::validate::{
    field, next_id, validate_root_name, validate_slug, validate_tree,
};
use crate::directory::{DirectoryError, EmployeeDirectory, NodeBinding};

pub(crate) const ORG_CONFLICT: &str = "组织资料已更新，请刷新再试";

fn validate_department(
    meta: &CompanyMeta,
    id: Option<i64>,
    name: &str,
    parent: Option<i64>,
) -> Result<(), String> {
    field(name, "部门名称", 128)?;
    if meta
        .departments
        .iter()
        .any(|d| d.name == name && Some(d.id) != id)
    {
        return Err("部门名称已存在".into());
    }
    if let Some(parent) = parent {
        if !meta.departments.iter().any(|d| d.id == parent) {
            return Err(format!("找不到部门编号 {parent}"));
        }
        if id == Some(parent) {
            return Err("部门不能是自己的上级".into());
        }
        let mut parents: HashMap<i64, Option<i64>> = meta
            .departments
            .iter()
            .map(|d| (d.id, d.parent_id))
            .collect();
        if let Some(id) = id {
            parents.insert(id, Some(parent));
        }
        validate_tree(&parents, "部门")?;
    } else if let Some(id) = id {
        let mut parents: HashMap<i64, Option<i64>> = meta
            .departments
            .iter()
            .map(|d| (d.id, d.parent_id))
            .collect();
        parents.insert(id, None);
        validate_tree(&parents, "部门")?;
    }
    Ok(())
}

fn validate_role(
    meta: &CompanyMeta,
    id: &str,
    title: &str,
    department_id: i64,
) -> Result<(), String> {
    validate_slug(id, "岗位")?;
    field(title, "岗位名称", 128)?;
    if !meta.departments.iter().any(|d| d.id == department_id) {
        return Err(format!("找不到部门编号 {department_id}"));
    }
    if meta
        .roles
        .iter()
        .any(|r| r.department_id == department_id && r.title == title && r.id != id)
    {
        return Err("部门内已有同名岗位".into());
    }
    Ok(())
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
        validate_department(session.meta(), None, name, parent_id)
            .map_err(DirectoryError::Invalid)?;
        let id = next_id(session.meta().departments.iter().map(|d| &d.id))?;
        let mut meta = session.meta().clone();
        meta.departments.push(CompanyDepartment {
            id,
            name: name.to_owned(),
            parent_id,
        });
        session.set_meta(meta)?;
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
        expected: &CompanyDepartment,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), DirectoryError> {
        self.update_department(expected.id, Some(expected), name, parent_id)
    }

    fn update_department(
        &self,
        id: i64,
        expected: Option<&CompanyDepartment>,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let current = session
            .meta()
            .departments
            .iter()
            .find(|d| d.id == id)
            .cloned();
        if let Some(expected) = expected {
            if current.as_ref() != Some(expected) {
                return Err(DirectoryError::Conflict(ORG_CONFLICT.into()));
            }
        } else if current.is_none() {
            return Err(DirectoryError::NotFound(format!("找不到部门编号 {id}")));
        }
        validate_department(session.meta(), Some(id), name, parent_id)
            .map_err(DirectoryError::Invalid)?;
        let mut meta = session.meta().clone();
        if let Some(department) = meta.departments.iter_mut().find(|d| d.id == id) {
            department.name = name.to_owned();
            department.parent_id = parent_id;
        }
        session.set_meta(meta)?;
        session.commit(self)
    }

    pub fn add_role(
        &self,
        id: &str,
        title: &str,
        department_id: i64,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        validate_role(session.meta(), id, title, department_id).map_err(DirectoryError::Invalid)?;
        if session.meta().roles.iter().any(|r| r.id == id) {
            return Err(DirectoryError::Duplicate(format!("岗位编号 {id} 已存在")));
        }
        let mut meta = session.meta().clone();
        meta.roles.push(CompanyRole {
            id: id.to_owned(),
            title: title.to_owned(),
            department_id,
        });
        session.set_meta(meta)?;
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
        let current = session.meta().roles.iter().find(|r| r.id == id).cloned();
        if let Some(expected) = expected {
            if current.as_ref() != Some(expected) {
                return Err(DirectoryError::Conflict(ORG_CONFLICT.into()));
            }
        } else if current.is_none() {
            return Err(DirectoryError::NotFound(format!("找不到岗位 {id}")));
        }
        validate_role(session.meta(), id, title, department_id).map_err(DirectoryError::Invalid)?;
        let mut meta = session.meta().clone();
        if let Some(role) = meta.roles.iter_mut().find(|r| r.id == id) {
            role.title = title.to_owned();
            role.department_id = department_id;
        }
        session.set_meta(meta)?;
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
