//! Department-level permission grants, revocations and clears.
//!
//! Only the operator or a Boss-level employee may change department-scoped
//! overrides. The override itself is stored once per department and applies
//! dynamically to every employee in that department subtree.

use super::*;

fn authorize_department_manage(
    store: &CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    department_id: i64,
    capability: &str,
    authority: &str,
) -> AppResult<bool> {
    if department_id <= 0 || org.department(department_id).is_none() {
        return Err(invalid(format!("找不到部门 {department_id}")));
    }
    if actor == "operator" {
        return Ok(true);
    }
    if org.member(actor).is_none() {
        return Err(denied("操作者不是公司员工"));
    }
    if actor_level(store, actor)? < LEVEL_BOSS {
        return Err(denied("只有总智能体或操作者可以管理部门级权限"));
    }
    let caps = effective_capabilities(store, org, actor)?;
    if !caps.contains(authority) {
        return Err(denied("缺少管理部门级权限的授权"));
    }
    if !caps.contains(capability) {
        return Err(denied("不能授予或回收自己不具备的能力"));
    }
    Ok(false)
}

pub fn set_department_override(
    store: &mut CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    department_id: i64,
    capability: &str,
    effect: OverrideEffect,
) -> AppResult<()> {
    let authority = match effect {
        OverrideEffect::Grant => capabilities::PERMISSION_GRANT,
        OverrideEffect::Revoke => capabilities::PERMISSION_REVOKE,
    };
    let operator =
        authorize_department_manage(store, org, actor, department_id, capability, authority)?;
    store.set_department_override(actor, department_id, capability, effect)?;
    if !operator {
        super::cascade_delegated_grants(store, org, actor, actor)?;
    }
    Ok(())
}

pub fn clear_department_override(
    store: &mut CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    department_id: i64,
    capability: &str,
) -> AppResult<()> {
    let operator = authorize_department_manage(
        store,
        org,
        actor,
        department_id,
        capability,
        capabilities::PERMISSION_REVOKE,
    )?;
    store.clear_department_override(actor, department_id, capability)?;
    if !operator {
        super::cascade_delegated_grants(store, org, actor, actor)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::permission_policy::{OrgDepartment, OrgMember};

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
                    id: "GH-0000".into(),
                    manager_id: None,
                    department_id: None,
                },
                OrgMember {
                    id: "GH-0002".into(),
                    manager_id: Some("GH-0000".into()),
                    department_id: Some(1),
                },
                OrgMember {
                    id: "GH-0003".into(),
                    manager_id: Some("GH-0002".into()),
                    department_id: Some(1),
                },
                OrgMember {
                    id: "GH-0004".into(),
                    manager_id: Some("GH-0002".into()),
                    department_id: Some(2),
                },
                OrgMember {
                    id: "GH-0005".into(),
                    manager_id: None,
                    department_id: Some(3),
                },
            ])
    }

    fn setup() -> (CompanyPermissions, OrganizationPolicy) {
        let mut store = CompanyPermissions::in_memory().unwrap();
        let org = org();
        set_employee_level(&mut store, &org, "operator", "GH-0000", LEVEL_BOSS).unwrap();
        set_employee_level(
            &mut store,
            &org,
            "operator",
            "GH-0002",
            LEVEL_DEPARTMENT_HEAD,
        )
        .unwrap();
        for id in ["GH-0003", "GH-0004", "GH-0005"] {
            set_employee_level(&mut store, &org, "operator", id, LEVEL_EMPLOYEE).unwrap();
        }
        (store, org)
    }

    #[test]
    fn department_override_covers_subtree_and_employee_wins() {
        let (mut store, org) = setup();
        set_department_override(
            &mut store,
            &org,
            "GH-0000",
            1,
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Grant,
        )
        .unwrap();
        for id in ["GH-0002", "GH-0003", "GH-0004"] {
            assert!(
                effective_capabilities(&store, &org, id)
                    .unwrap()
                    .contains(capabilities::DEVELOPER_SHELL),
                "{id}"
            );
        }
        assert!(
            !effective_capabilities(&store, &org, "GH-0005")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
        set_department_override(
            &mut store,
            &org,
            "GH-0000",
            2,
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Revoke,
        )
        .unwrap();
        assert!(
            !effective_capabilities(&store, &org, "GH-0004")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
        assert!(
            effective_capabilities(&store, &org, "GH-0003")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
        set_override(
            &mut store,
            &org,
            "GH-0000",
            "GH-0004",
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Grant,
        )
        .unwrap();
        assert!(
            effective_capabilities(&store, &org, "GH-0004")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
        let access = PermissionAccess::for_employee_in_org(&store, &org, "GH-0004").unwrap();
        assert!(access.allows(&ToolCapability::parse(capabilities::DEVELOPER_SHELL).unwrap()));
    }

    #[test]
    fn only_operator_or_boss_manages_department_overrides() {
        let (mut store, org) = setup();
        let error = set_department_override(
            &mut store,
            &org,
            "GH-0002",
            1,
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Grant,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert!(
            set_department_override(
                &mut store,
                &org,
                "operator",
                1,
                capabilities::DEVELOPER_SHELL,
                OverrideEffect::Grant,
            )
            .is_ok()
        );
        assert!(
            set_department_override(
                &mut store,
                &org,
                "GH-0000",
                99,
                capabilities::DEVELOPER_SHELL,
                OverrideEffect::Grant,
            )
            .is_err()
        );
    }

    #[test]
    fn losing_capability_cascades_department_grants() {
        let (mut store, org) = setup();
        set_department_override(
            &mut store,
            &org,
            "GH-0000",
            1,
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Grant,
        )
        .unwrap();
        assert!(
            effective_capabilities(&store, &org, "GH-0003")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
        set_override(
            &mut store,
            &org,
            "operator",
            "GH-0000",
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Revoke,
        )
        .unwrap();
        assert!(
            !effective_capabilities(&store, &org, "GH-0003")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
        assert!(
            store
                .department_grants_issued_by("GH-0000")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn new_department_member_inherits_override_dynamically() {
        let (mut store, org) = setup();
        set_department_override(
            &mut store,
            &org,
            "operator",
            1,
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Grant,
        )
        .unwrap();
        let mut members: Vec<OrgMember> = org.members.values().cloned().collect();
        members.push(OrgMember {
            id: "GH-0006".into(),
            manager_id: None,
            department_id: Some(2),
        });
        let expanded = org.with_members(members);
        set_employee_level(&mut store, &expanded, "operator", "GH-0006", LEVEL_EMPLOYEE).unwrap();
        assert!(
            effective_capabilities(&store, &expanded, "GH-0006")
                .unwrap()
                .contains(capabilities::DEVELOPER_SHELL)
        );
    }
}
