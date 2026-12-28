use std::collections::{HashMap, HashSet};

use graphite_company_model::{
    DepartmentRef, EMPLOYEE_NODE_VERSION, EmployeeId, EmployeeNode, EmployeeProfile,
    EmploymentStatus,
};

use super::{EditSession, EmployeeEdit};
use crate::Model;
use crate::directory::validate::{field, validate_slug, validate_tree};
use crate::directory::{DirectoryError, EmployeeDirectory, NodeBinding, is_canvas_visible};

pub(crate) const STAFF_CONFLICT: &str = "档案已更新，请刷新再试";

fn validate_edit(
    session: &EditSession,
    id: &EmployeeId,
    edit: &EmployeeEdit,
    department: Option<&DepartmentRef>,
) -> Result<(), String> {
    field(&edit.name, "姓名", 128)?;
    if !edit.direction.is_empty() {
        field(&edit.direction, "方向", 1024)?;
    }
    if let Some(acting) = &edit.acting {
        field(acting, "暂代职责", 1024)?;
    }
    if let Some(manager) = &edit.manager_id {
        if manager == id {
            return Err("上级不能是本人".into());
        }
        let present = session
            .employee(manager)
            .is_some_and(|node| is_canvas_visible(node.profile.status));
        if !present {
            return Err(format!("试用库中没有在职员工 {manager}"));
        }
        let mut parents: HashMap<EmployeeId, Option<EmployeeId>> = session
            .employees()
            .iter()
            .filter(|node| is_canvas_visible(node.profile.status))
            .map(|node| (node.employee_id.clone(), node.profile.manager_id.clone()))
            .collect();
        parents.insert(id.clone(), Some(manager.clone()));
        validate_tree(&parents, "汇报")?;
    }
    for (ids, label, action) in [
        (&edit.role_ids, "岗位", "找不到岗位"),
        (&edit.skills, "技能", "技能编号无效或重复"),
    ] {
        let mut seen = HashSet::new();
        for item in ids {
            if validate_slug(item, label).is_err() || !seen.insert(item) {
                return Err(format!("{label}编号无效或重复"));
            }
            if label == "岗位"
                && !session
                    .departments()
                    .iter()
                    .any(|department| department.roles.iter().any(|r| r.id == *item))
            {
                return Err(format!("{action} {item}"));
            }
        }
    }
    if let Some(department) = department {
        let exists = session
            .departments()
            .iter()
            .any(|item| item.id == department.id && item.name == department.name);
        if !exists {
            return Err("部门不存在，请使用部门列表中的完整名称或清空归属".into());
        }
    }
    Ok(())
}

fn ensure_skills(session: &mut EditSession, skills: &[String]) -> Result<(), DirectoryError> {
    let mut meta = session.meta().clone();
    let mut changed = false;
    for skill in skills {
        if !meta.skill_labels.contains_key(skill) {
            meta.skill_labels.insert(skill.clone(), None);
            changed = true;
        }
    }
    if changed {
        session.set_meta(meta)?;
    }
    Ok(())
}

fn updated_node(
    session: &mut EditSession,
    id: &EmployeeId,
    edit: &EmployeeEdit,
    expected_version: Option<u64>,
) -> Result<NodeBinding, DirectoryError> {
    let current = session
        .employee(id)
        .cloned()
        .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
    validate_edit(session, id, edit, current.profile.department.as_ref())
        .map_err(DirectoryError::Invalid)?;
    ensure_skills(session, &edit.skills)?;
    let mut node = current;
    edit.apply_to(&mut node.profile);
    session.put_employee(node, expected_version)
}

impl EmployeeDirectory {
    pub fn add_employee(
        &self,
        employee_id: &EmployeeId,
        status: EmploymentStatus,
        department: Option<DepartmentRef>,
        edit: &EmployeeEdit,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        if session.employee(employee_id).is_some() {
            return Err(DirectoryError::Duplicate(format!(
                "工号 {employee_id} 已存在"
            )));
        }
        validate_edit(&session, employee_id, edit, department.as_ref())
            .map_err(DirectoryError::Invalid)?;
        ensure_skills(&mut session, &edit.skills)?;
        let node = EmployeeNode {
            schema_version: EMPLOYEE_NODE_VERSION,
            employee_id: employee_id.clone(),
            profile: EmployeeProfile {
                name: edit.name.clone(),
                display_number: employee_id.to_string(),
                kind: None,
                status,
                direction: edit.direction.clone(),
                acting: edit.acting.clone(),
                manager_id: edit.manager_id.clone(),
                department,
                role_ids: edit.role_ids.clone(),
                skills: edit.skills.clone(),
                start_date: None,
                appointments: Vec::new(),
            },
            memories: Vec::new(),
            reviews: Vec::new(),
            avatar: None,
        };
        let binding = session.put_employee(node, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    /// 对照表单打开时的完整 StaffEdit 字段，只比较档案字段，不比较标签等无关数据。
    pub fn update_employee(
        &self,
        id: &EmployeeId,
        expected: &EmployeeEdit,
        edit: &EmployeeEdit,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let current = session
            .employee(id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
        if !expected.matches_profile(&current.profile) {
            return Err(DirectoryError::Conflict(STAFF_CONFLICT.into()));
        }
        let binding = updated_node(&mut session, id, edit, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    /// 按节点版本更新档案；版本不匹配由命令引擎映射为 VersionConflict。
    pub fn update_employee_at_version(
        &self,
        id: &EmployeeId,
        expected_version: u64,
        edit: &EmployeeEdit,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let binding = updated_node(&mut session, id, edit, Some(expected_version))?;
        session.commit(self)?;
        Ok(binding)
    }

    /// Atomically update staff fields, display number and formal department
    /// after validating the expected profile snapshot.
    pub fn update_profile(
        &self,
        id: &EmployeeId,
        expected: Option<&EmployeeEdit>,
        edit: &EmployeeEdit,
        display_number: Option<&str>,
        department: Option<Option<DepartmentRef>>,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .employee(id)
            .cloned()
            .filter(|node| is_canvas_visible(node.profile.status))
            .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
        if let Some(expected) = expected
            && !expected.matches_profile(&node.profile)
        {
            return Err(DirectoryError::Conflict(STAFF_CONFLICT.into()));
        }
        let department = match department {
            Some(department) => department,
            None => node.profile.department.clone(),
        };
        validate_edit(&session, id, edit, department.as_ref()).map_err(DirectoryError::Invalid)?;
        ensure_skills(&mut session, &edit.skills)?;
        if let Some(display_number) = display_number {
            let parsed = EmployeeId::parse(display_number.trim())
                .map_err(|_| DirectoryError::Invalid("展示编号须为 GH- 加四位数字".into()))?;
            let normalized = parsed.to_string();
            for other in session.employees() {
                if other.employee_id == *id || !is_canvas_visible(other.profile.status) {
                    continue;
                }
                let current = if other.profile.display_number.is_empty() {
                    other.employee_id.to_string()
                } else {
                    other.profile.display_number.clone()
                };
                if current == normalized {
                    return Err(DirectoryError::Duplicate(format!(
                        "展示编号 {normalized} 已被在职员工 {} 使用",
                        other.employee_id
                    )));
                }
            }
            node.profile.display_number = normalized;
        }
        if node.profile.display_number.is_empty() {
            node.profile.display_number = id.to_string();
        }
        edit.apply_to(&mut node.profile);
        node.profile.department = department;
        let binding = session.put_employee(node, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    pub fn reassign_employee(
        &self,
        id: &EmployeeId,
        expected: &EmployeeEdit,
        manager_id: Option<&EmployeeId>,
        role_ids: Vec<String>,
        department: Option<DepartmentRef>,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut current = session
            .employee(id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
        if !expected.matches_profile(&current.profile) {
            return Err(DirectoryError::Conflict(STAFF_CONFLICT.into()));
        }
        let mut edit = EmployeeEdit::from_profile(&current.profile);
        edit.manager_id = manager_id.cloned();
        edit.role_ids = role_ids;
        validate_edit(&session, id, &edit, department.as_ref()).map_err(DirectoryError::Invalid)?;
        ensure_skills(&mut session, &edit.skills)?;
        edit.apply_to(&mut current.profile);
        current.profile.department = department;
        let binding = session.put_employee(current, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    /// 自动分配首个未占用的四位工号并以试用状态创建员工；历史工号（含离任）不复用。
    pub fn add_trial(&self, edit: &EmployeeEdit) -> Result<EmployeeId, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let used: HashSet<&EmployeeId> =
            session.employees().iter().map(|n| &n.employee_id).collect();
        let employee_id = (1..=9999u32)
            .map(|n| format!("GH-{n:04}"))
            .filter_map(|text| EmployeeId::parse(&text).ok())
            .find(|candidate| !used.contains(candidate))
            .ok_or_else(|| DirectoryError::Invalid("四位员工工号已用尽".into()))?;
        let occupied_display: HashSet<String> = session
            .employees()
            .iter()
            .filter(|node| is_canvas_visible(node.profile.status))
            .map(|node| {
                if node.profile.display_number.is_empty() {
                    node.employee_id.to_string()
                } else {
                    node.profile.display_number.clone()
                }
            })
            .collect();
        let display_number = (1..=9999u32)
            .map(|n| format!("GH-{n:04}"))
            .find(|candidate| !occupied_display.contains(candidate))
            .ok_or_else(|| DirectoryError::Invalid("展示编号已用尽".into()))?;
        validate_edit(&session, &employee_id, edit, None).map_err(DirectoryError::Invalid)?;
        ensure_skills(&mut session, &edit.skills)?;
        let node = EmployeeNode {
            schema_version: EMPLOYEE_NODE_VERSION,
            employee_id: employee_id.clone(),
            profile: EmployeeProfile {
                name: edit.name.clone(),
                display_number,
                kind: None,
                status: EmploymentStatus::Trial,
                direction: edit.direction.clone(),
                acting: edit.acting.clone(),
                manager_id: edit.manager_id.clone(),
                department: None,
                role_ids: edit.role_ids.clone(),
                skills: edit.skills.clone(),
                start_date: None,
                appointments: Vec::new(),
            },
            memories: Vec::new(),
            reviews: Vec::new(),
            avatar: None,
        };
        session.put_employee(node, None)?;
        session.commit(self)?;
        Ok(employee_id)
    }

    /// Persist the employee node's gallery center in the overview document.
    pub fn set_employee_position(
        &self,
        id: &EmployeeId,
        x: f64,
        y: f64,
    ) -> Result<NodeBinding, DirectoryError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(DirectoryError::Invalid("员工位置必须是有限数字".into()));
        }
        let mut session = EditSession::begin(self)?;
        session
            .employee(id)
            .filter(|node| is_canvas_visible(node.profile.status))
            .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
        let binding = session.set_employee_position(id, x, y)?;
        session.commit(self)?;
        Ok(binding)
    }

    /// 仅改变正式部门归属，保留汇报、岗位、技能与任职状态；员工须在任。
    pub fn set_department(
        &self,
        id: &EmployeeId,
        department: Option<DepartmentRef>,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .employee(id)
            .cloned()
            .filter(|node| is_canvas_visible(node.profile.status))
            .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
        if let Some(department) = &department {
            let exists = session
                .departments()
                .iter()
                .any(|item| item.id == department.id && item.name == department.name);
            if !exists {
                return Err(DirectoryError::Invalid(
                    "部门不存在，请使用部门列表中的完整名称或清空归属".into(),
                ));
            }
        }
        node.profile.department = department;
        let binding = session.put_employee(node, None)?;
        session.commit(self)?;
        Ok(binding)
    }

    /// Soft-dismiss an active employee: keep the node, employee id, avatar,
    /// memories, tags and history, but mark the profile as Departed so the
    /// employee disappears from active rosters and cannot run agents.
    pub fn dismiss_employee(
        &self,
        id: &EmployeeId,
        expected_version: Option<u64>,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .employee(id)
            .cloned()
            .filter(|node| is_canvas_visible(node.profile.status))
            .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
        node.profile.status = EmploymentStatus::Departed;
        node.profile.acting = None;
        let binding = session.put_employee(node, expected_version)?;
        session.commit(self)?;
        Ok(binding)
    }

    pub fn remove_employee(
        &self,
        id: &EmployeeId,
        expected_version: u64,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        session.remove_employee(id, Some(expected_version))?;
        session.commit(self)
    }

    pub fn set_employee_avatar(
        &self,
        id: &EmployeeId,
        expected_version: u64,
        bytes: &[u8],
    ) -> Result<NodeBinding, DirectoryError> {
        Model::from_glb(bytes, id.as_str())
            .map_err(|e| DirectoryError::Invalid(format!("固定形象 GLB 无效，{e}")))?;
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .employee(id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))?;
        let asset = session.put_asset(bytes);
        node.avatar = Some(asset);
        let binding = session.put_employee(node, Some(expected_version))?;
        session.commit(self)?;
        Ok(binding)
    }

    pub fn clear_employee_avatar(
        &self,
        id: &EmployeeId,
        expected_version: u64,
    ) -> Result<NodeBinding, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .employee(id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))?;
        node.avatar = None;
        let binding = session.put_employee(node, Some(expected_version))?;
        session.commit(self)?;
        Ok(binding)
    }
}
