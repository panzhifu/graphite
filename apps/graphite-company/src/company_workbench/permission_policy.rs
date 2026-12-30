//! Hierarchy-aware permission policy on top of the company permission store.
//!
//! Organization data (reporting lines and department tree) is supplied as a
//! snapshot; grants are validated against the actor's effective capabilities
//! and lower-level/department authority, then delegated overrides are cascaded
//! when an actor loses a capability it had granted.

use std::collections::BTreeMap;

use pg_employee::directory::DirectorySnapshot;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_tool_api::ToolCapability;

use super::permissions::{
    CompanyPermissions, DEFAULT_BOSS_ID, DEFAULT_LEVEL, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD,
    LEVEL_EMPLOYEE, OverrideEffect, capabilities,
};

mod department;
pub use department::{clear_department_override, set_department_override};

/// Effective capabilities including department subtree overrides.
pub fn effective_capabilities(
    store: &CompanyPermissions,
    org: &OrganizationPolicy,
    employee_id: &str,
) -> AppResult<std::collections::BTreeSet<String>> {
    let chain = org
        .member(employee_id)
        .and_then(|member| member.department_id)
        .map(|department_id| org.department_chain(department_id))
        .unwrap_or_default();
    store.effective_capabilities_with_departments(employee_id, &chain)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgMember {
    pub id: String,
    pub manager_id: Option<String>,
    pub department_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgDepartment {
    pub id: i64,
    pub parent_id: Option<i64>,
}

/// Access identity passed to the unified tool runtime. The runtime capability
/// gate checks every visible/executable tool against `allows`.
#[derive(Debug, Clone)]
pub struct PermissionAccess {
    pub principal: String,
    pub is_operator: bool,
    pub capabilities: std::collections::BTreeSet<ToolCapability>,
}

impl PermissionAccess {
    pub fn operator() -> Self {
        Self {
            principal: "operator".into(),
            is_operator: true,
            capabilities: std::collections::BTreeSet::new(),
        }
    }

    pub fn for_employee(store: &CompanyPermissions, employee_id: &str) -> AppResult<Self> {
        let capabilities = store
            .effective_capabilities(employee_id)?
            .into_iter()
            .filter_map(|value| ToolCapability::parse(&value).ok())
            .collect();
        Ok(Self {
            principal: employee_id.to_owned(),
            is_operator: false,
            capabilities,
        })
    }

    pub fn for_employee_in_org(
        store: &CompanyPermissions,
        org: &OrganizationPolicy,
        employee_id: &str,
    ) -> AppResult<Self> {
        let capabilities = effective_capabilities(store, org, employee_id)?
            .into_iter()
            .filter_map(|value| ToolCapability::parse(&value).ok())
            .collect();
        Ok(Self {
            principal: employee_id.to_owned(),
            is_operator: false,
            capabilities,
        })
    }

    pub fn allows(&self, capability: &ToolCapability) -> bool {
        self.is_operator || self.capabilities.contains(capability)
    }
}

#[derive(Debug, Clone, Default)]
pub struct OrganizationPolicy {
    members: BTreeMap<String, OrgMember>,
    departments: BTreeMap<i64, OrgDepartment>,
    supervisors: BTreeMap<i64, String>,
}

impl OrganizationPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_members(mut self, members: impl IntoIterator<Item = OrgMember>) -> Self {
        self.members = members
            .into_iter()
            .map(|member| (member.id.clone(), member))
            .collect();
        self
    }

    pub fn with_departments(
        mut self,
        departments: impl IntoIterator<Item = OrgDepartment>,
    ) -> Self {
        self.departments = departments
            .into_iter()
            .map(|department| (department.id, department))
            .collect();
        self
    }

    pub fn with_supervisors(
        mut self,
        supervisors: impl IntoIterator<Item = (i64, String)>,
    ) -> Self {
        self.supervisors = supervisors.into_iter().collect();
        self
    }

    /// Build the policy view from the company overview snapshot.
    pub fn from_snapshot(snapshot: &DirectorySnapshot) -> Self {
        let members = snapshot.employees.iter().map(|node| OrgMember {
            id: node.employee_id.to_string(),
            manager_id: node.profile.manager_id.as_ref().map(ToString::to_string),
            department_id: node
                .profile
                .department
                .as_ref()
                .map(|department| department.id),
        });
        let departments = snapshot.departments.iter().map(|department| OrgDepartment {
            id: department.id,
            parent_id: department.parent_id,
        });
        let supervisors = snapshot.departments.iter().filter_map(|department| {
            department
                .supervisor_employee_id
                .as_ref()
                .map(|supervisor| (department.id, supervisor.to_string()))
        });
        Self::new()
            .with_members(members)
            .with_departments(departments)
            .with_supervisors(supervisors)
    }

    pub fn member(&self, id: &str) -> Option<&OrgMember> {
        self.members.get(id)
    }

    pub fn department(&self, id: i64) -> Option<&OrgDepartment> {
        self.departments.get(&id)
    }

    /// Reporting-chain ancestry (direct or indirect manager), excluding self.
    pub fn is_reporting_ancestor(&self, ancestor: &str, target: &str) -> bool {
        if ancestor == target {
            return false;
        }
        let mut current = self
            .member(target)
            .and_then(|member| member.manager_id.as_deref());
        let mut steps = 0;
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            steps += 1;
            if steps > self.members.len() {
                break;
            }
            current = self
                .member(id)
                .and_then(|member| member.manager_id.as_deref());
        }
        false
    }

    /// Department itself and all parent departments, nearest first.
    pub fn department_chain(&self, department_id: i64) -> Vec<i64> {
        let mut chain = Vec::new();
        let mut current = Some(department_id);
        while let Some(id) = current {
            if chain.contains(&id) {
                break;
            }
            chain.push(id);
            current = self
                .department(id)
                .and_then(|department| department.parent_id);
        }
        chain
    }

    /// True when `actor` supervises the target's department or an ancestor
    /// department (a department head manages the department and its children).
    pub fn is_department_supervisor_of(
        &self,
        store: &CompanyPermissions,
        actor: &str,
        target: &str,
    ) -> AppResult<bool> {
        let Some(department_id) = self.member(target).and_then(|member| member.department_id)
        else {
            return Ok(false);
        };
        self.supervises_department(store, actor, department_id)
    }

    pub fn supervises_department(
        &self,
        store: &CompanyPermissions,
        actor: &str,
        department_id: i64,
    ) -> AppResult<bool> {
        let _ = store;
        for id in self.department_chain(department_id) {
            if self.supervisors.get(&id).map(String::as_str) == Some(actor) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn department_member_ids(&self, department_id: i64) -> Vec<&str> {
        self.members
            .values()
            .filter(|member| {
                member
                    .department_id
                    .is_some_and(|id| self.department_chain(id).contains(&department_id))
            })
            .map(|member| member.id.as_str())
            .collect()
    }
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message.into())
}

fn denied(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::PermissionDenied, message.into())
}

fn actor_level(store: &CompanyPermissions, actor: &str) -> AppResult<u32> {
    Ok(store.employee_level(actor)?.unwrap_or(DEFAULT_LEVEL))
}

/// Validate that `actor` may manage `target` (and optionally assign a new
/// level). Returns `true` when the actor is the human operator super-root.
fn authorize_manage(
    store: &CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    target: &str,
    new_level: Option<u32>,
) -> AppResult<bool> {
    if org.member(target).is_none() {
        return Err(invalid(format!("找不到员工 {target}")));
    }
    if actor == "operator" {
        return Ok(true);
    }
    if actor == target {
        return Err(denied("不能修改自己的权限"));
    }
    if org.member(actor).is_none() {
        return Err(denied("操作者不是公司员工"));
    }
    let actor_level_value = actor_level(store, actor)?;
    let target_level_value = actor_level(store, target)?;
    if actor_level_value <= target_level_value {
        return Err(denied("只能管理比自己等级低的员工"));
    }
    if let Some(new_level) = new_level
        && new_level >= actor_level_value
    {
        return Err(denied("不能授予不低于自己的权限等级"));
    }
    let effective = effective_capabilities(store, org, actor)?;
    let global = effective.contains(capabilities::PERMISSION_GRANT);
    let department_grant = effective.contains(capabilities::PERMISSION_GRANT_DEPARTMENT)
        && org.is_department_supervisor_of(store, actor, target)?;
    if !global && !department_grant {
        return Err(denied("缺少管理该员工权限的授权"));
    }
    Ok(false)
}

fn cascade_delegated_grants(
    store: &mut CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    changed: &str,
) -> AppResult<()> {
    let effective = effective_capabilities(store, org, changed)?;
    let can_delegate = effective.contains(capabilities::PERMISSION_GRANT)
        || effective.contains(capabilities::PERMISSION_GRANT_DEPARTMENT);
    let issued = store.grants_issued_by(changed)?;
    for (grantee, capability) in issued {
        if !can_delegate || !effective.contains(&capability) {
            store.clear_override(actor, &grantee, &capability)?;
        }
    }
    for (department_id, capability) in store.department_grants_issued_by(changed)? {
        if !can_delegate || !effective.contains(&capability) {
            store.clear_department_override(actor, department_id, &capability)?;
        }
    }
    Ok(())
}

/// Set a target employee's permission level with hierarchy and subset checks.
pub fn set_employee_level(
    store: &mut CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    target: &str,
    level: u32,
) -> AppResult<()> {
    if level >= LEVEL_BOSS && target != DEFAULT_BOSS_ID && org.member(DEFAULT_BOSS_ID).is_some() {
        return Err(denied("公司只能有一个总智能体（GH-0000）"));
    }
    let operator = authorize_manage(store, org, actor, target, Some(level))?;
    let level_spec = store
        .level(level)?
        .ok_or_else(|| invalid(format!("权限等级 {level} 不存在")))?;
    if !operator {
        let actor_caps = effective_capabilities(store, org, actor)?;
        if !level_spec.capabilities.is_subset(&actor_caps) {
            return Err(denied("目标等级包含操作者不具备的能力"));
        }
    }
    store.set_employee_level(actor, target, level)?;
    cascade_delegated_grants(store, org, actor, target)
}

/// Grant or revoke one capability override for a target employee.
pub fn set_override(
    store: &mut CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    target: &str,
    capability: &str,
    effect: OverrideEffect,
) -> AppResult<()> {
    let operator = authorize_manage(store, org, actor, target, None)?;
    if !operator {
        let actor_caps = effective_capabilities(store, org, actor)?;
        if !actor_caps.contains(capability) {
            return Err(denied("不能授予或回收自己不具备的能力"));
        }
    }
    store.set_override(actor, target, capability, effect)?;
    cascade_delegated_grants(store, org, actor, target)
}

/// Clear a capability override, restoring the level default.
pub fn clear_override(
    store: &mut CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    target: &str,
    capability: &str,
) -> AppResult<()> {
    let operator = authorize_manage(store, org, actor, target, None)?;
    if !operator {
        let actor_caps = effective_capabilities(store, org, actor)?;
        if !actor_caps.contains(capability) {
            return Err(denied("不能操作自己不具备的能力"));
        }
    }
    store.clear_override(actor, target, capability)?;
    cascade_delegated_grants(store, org, actor, target)
}

/// Set or clear a department supervisor. Only the operator or a global
/// permission manager (Boss) may change supervisors.
pub fn validate_department_supervisor(
    store: &CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    department_id: i64,
    supervisor: Option<&str>,
) -> AppResult<()> {
    if department_id <= 0 || org.department(department_id).is_none() {
        return Err(invalid(format!("找不到部门 {department_id}")));
    }
    if let Some(supervisor) = supervisor
        && org.member(supervisor).is_none()
    {
        return Err(invalid(format!("找不到员工 {supervisor}")));
    }
    if actor != "operator" {
        if org.member(actor).is_none() {
            return Err(denied("操作者不是公司员工"));
        }
        let caps = effective_capabilities(store, org, actor)?;
        if !caps.contains(capabilities::PERMISSION_GRANT) {
            return Err(denied("只有总智能体或操作者可以设置部门总管"));
        }
        if actor_level(store, actor)? <= LEVEL_DEPARTMENT_HEAD {
            return Err(denied("只有更高级别可以设置部门总管"));
        }
    }
    Ok(())
}

/// Default capability check for an employee name used by future tool runtime
/// integration tests.
pub fn capability_for_level(level: u32) -> AppResult<Vec<&'static str>> {
    match level {
        LEVEL_EMPLOYEE => Ok(vec![
            capabilities::TASK_READ,
            capabilities::DOCUMENT_READ,
            capabilities::AVATAR_EDIT_SELF,
        ]),
        LEVEL_DEPARTMENT_HEAD => Ok(vec![
            capabilities::TASK_ASSIGN,
            capabilities::TASK_REVIEW,
            capabilities::PERMISSION_GRANT_DEPARTMENT,
        ]),
        LEVEL_BOSS => Ok(vec![
            capabilities::PERMISSION_GRANT,
            capabilities::DEVELOPER_SHELL,
            capabilities::DEVELOPER_WORKTREE,
        ]),
        _ => Err(invalid(format!("权限等级 {level} 不存在"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};

    fn org() -> OrganizationPolicy {
        OrganizationPolicy::new()
            .with_departments([
                OrgDepartment {
                    id: 1,
                    parent_id: None,
                },
                OrgDepartment {
                    id: 2,
                    parent_id: Some(1),
                },
                OrgDepartment {
                    id: 3,
                    parent_id: None,
                },
            ])
            .with_members([
                OrgMember {
                    id: "GH-0001".into(),
                    manager_id: None,
                    department_id: None,
                },
                OrgMember {
                    id: "GH-0002".into(),
                    manager_id: Some("GH-0001".into()),
                    department_id: Some(1),
                },
                OrgMember {
                    id: "GH-0003".into(),
                    manager_id: Some("GH-0002".into()),
                    department_id: Some(1),
                },
                OrgMember {
                    id: "GH-0004".into(),
                    manager_id: Some("GH-0001".into()),
                    department_id: Some(3),
                },
            ])
            .with_supervisors([(1, "GH-0002".to_owned())])
    }

    fn setup() -> (CompanyPermissions, OrganizationPolicy) {
        let mut store = CompanyPermissions::in_memory().unwrap();
        let org = org();
        set_employee_level(&mut store, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap();
        set_employee_level(
            &mut store,
            &org,
            "operator",
            "GH-0002",
            LEVEL_DEPARTMENT_HEAD,
        )
        .unwrap();
        set_employee_level(&mut store, &org, "operator", "GH-0003", LEVEL_EMPLOYEE).unwrap();
        set_employee_level(&mut store, &org, "operator", "GH-0004", LEVEL_EMPLOYEE).unwrap();
        (store, org)
    }

    #[test]
    fn only_default_boss_can_hold_boss_level_when_it_exists() {
        let mut store = CompanyPermissions::in_memory().unwrap();
        let org = OrganizationPolicy::new().with_members([
            OrgMember {
                id: "GH-0000".into(),
                manager_id: None,
                department_id: None,
            },
            OrgMember {
                id: "GH-0001".into(),
                manager_id: Some("GH-0000".into()),
                department_id: None,
            },
        ]);
        set_employee_level(&mut store, &org, "operator", "GH-0000", LEVEL_BOSS).unwrap();
        let error =
            set_employee_level(&mut store, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert!(error.message.contains("只能有一个总智能体"));
        assert_eq!(store.employee_level("GH-0001").unwrap(), None);
    }

    #[test]
    fn boss_and_department_head_manage_only_lower_levels() {
        let (mut store, org) = setup();
        set_employee_level(
            &mut store,
            &org,
            "GH-0001",
            "GH-0002",
            LEVEL_DEPARTMENT_HEAD,
        )
        .unwrap();
        assert!(
            set_employee_level(&mut store, &org, "GH-0002", "GH-0001", LEVEL_EMPLOYEE).is_err()
        );
        assert!(
            set_employee_level(&mut store, &org, "GH-0003", "GH-0004", LEVEL_EMPLOYEE).is_err()
        );
        // Employee cannot manage a peer.
        assert!(
            set_override(
                &mut store,
                &org,
                "GH-0003",
                "GH-0004",
                capabilities::TASK_ASSIGN,
                OverrideEffect::Grant
            )
            .is_err()
        );
        // Department head can manage an employee in a child department.
        let child = OrgMember {
            id: "GH-0005".into(),
            manager_id: None,
            department_id: Some(2),
        };
        let members = org
            .members
            .values()
            .cloned()
            .chain([child])
            .collect::<Vec<_>>();
        let org = org.clone().with_members(members);
        set_employee_level(&mut store, &org, "operator", "GH-0005", LEVEL_EMPLOYEE).unwrap();
        set_override(
            &mut store,
            &org,
            "GH-0002",
            "GH-0005",
            capabilities::TASK_ASSIGN,
            OverrideEffect::Grant,
        )
        .unwrap();
    }

    #[test]
    fn department_head_cannot_grant_missing_capability_or_outside_department() {
        let (mut store, org) = setup();
        assert!(
            set_override(
                &mut store,
                &org,
                "GH-0002",
                "GH-0003",
                capabilities::DEVELOPER_SHELL,
                OverrideEffect::Grant
            )
            .is_err()
        );
        assert!(
            set_override(
                &mut store,
                &org,
                "GH-0002",
                "GH-0004",
                capabilities::TASK_ASSIGN,
                OverrideEffect::Grant
            )
            .is_err()
        );
        set_override(
            &mut store,
            &org,
            "GH-0002",
            "GH-0003",
            capabilities::TASK_ASSIGN,
            OverrideEffect::Grant,
        )
        .unwrap();
        assert!(
            store
                .effective_capabilities("GH-0003")
                .unwrap()
                .contains(capabilities::TASK_ASSIGN)
        );
    }

    #[test]
    fn revoking_superior_capability_cascades_delegated_grants() {
        let (mut store, org) = setup();
        set_override(
            &mut store,
            &org,
            "GH-0002",
            "GH-0003",
            capabilities::TASK_ASSIGN,
            OverrideEffect::Grant,
        )
        .unwrap();
        assert!(
            store
                .effective_capabilities("GH-0003")
                .unwrap()
                .contains(capabilities::TASK_ASSIGN)
        );
        // Boss revokes TASK_ASSIGN from the department head, which cascades.
        set_override(
            &mut store,
            &org,
            "GH-0001",
            "GH-0002",
            capabilities::TASK_ASSIGN,
            OverrideEffect::Revoke,
        )
        .unwrap();
        assert!(
            !store
                .effective_capabilities("GH-0003")
                .unwrap()
                .contains(capabilities::TASK_ASSIGN)
        );
    }

    #[test]
    fn permission_access_mirrors_effective_capabilities() {
        let (store, _org) = setup();
        let boss = PermissionAccess::for_employee(&store, "GH-0001").unwrap();
        assert!(boss.allows(&ToolCapability::parse("developer.shell").unwrap()));
        let employee = PermissionAccess::for_employee(&store, "GH-0003").unwrap();
        assert!(employee.allows(&ToolCapability::parse("company.task.read").unwrap()));
        assert!(!employee.allows(&ToolCapability::parse("developer.shell").unwrap()));
        let operator = PermissionAccess::operator();
        assert!(operator.allows(&ToolCapability::parse("anything.at-all").unwrap()));
    }

    #[test]
    fn builds_policy_from_employee_overview_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let boss = company
            .add_trial(&StaffEdit {
                name: "总智能体".into(),
                direction: "管理".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company.add_department("研发", None).unwrap();
        let head = company
            .add_trial(&StaffEdit {
                name: "研发总管".into(),
                direction: "管理".into(),
                acting: None,
                manager_id: Some(boss.clone()),
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company.set_department(&head, Some("研发")).unwrap();
        let worker = company
            .add_trial(&StaffEdit {
                name: "研发员工".into(),
                direction: "开发".into(),
                acting: None,
                manager_id: Some(head.clone()),
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company.set_department(&worker, Some("研发")).unwrap();
        let snapshot = directory.snapshot().unwrap();
        let policy = OrganizationPolicy::from_snapshot(&snapshot);
        assert!(policy.is_reporting_ancestor(&boss, &head));
        assert!(policy.is_reporting_ancestor(&boss, &worker));
        assert!(policy.is_reporting_ancestor(&head, &worker));
        assert!(!policy.is_reporting_ancestor(&worker, &head));
        assert_eq!(
            policy.member(&worker).unwrap().department_id,
            Some(snapshot.departments[0].id)
        );
        assert_eq!(policy.department_chain(snapshot.departments[0].id).len(), 1);
    }

    #[test]
    fn only_operator_or_boss_can_validate_department_supervisor_change() {
        let (store, org) = setup();
        assert!(
            validate_department_supervisor(&store, &org, "GH-0002", 2, Some("GH-0003")).is_err()
        );
        assert!(
            validate_department_supervisor(&store, &org, "GH-0001", 2, Some("GH-0003")).is_ok()
        );
        assert!(validate_department_supervisor(&store, &org, "operator", 99, None).is_err());
    }
}
