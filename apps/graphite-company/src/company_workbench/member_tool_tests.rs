use super::*;
use crate::company_workbench::company_tools::{CompanyProfile, CompanyRuntime};
use crate::company_workbench::skill_store;
use pg_employee::directory::EmployeeDirectory;
use pg_tool_runtime::ToolRegistry;
use std::sync::Arc;

fn setup() -> (
    tempfile::TempDir,
    Arc<crate::company_workbench::company_tools::CompanyToolRegistry>,
    crate::company_workbench::permission_policy::PermissionAccess,
    CompanyPermissionContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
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
    assert_eq!(boss, "GH-0001");
    company.add_department("研发", None).unwrap();
    let department = company.organization().unwrap().departments[0].id;
    company.add_role("engineer", "工程师", department).unwrap();
    drop(company);
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    let CompanyRuntime {
        profile: _,
        access,
        context,
        registry,
        level: _,
    } = runtime;
    (dir, registry, access, context)
}

fn call(
    registry: &ToolRegistry<
        CompanyPermissionContext,
        crate::company_workbench::permission_policy::PermissionAccess,
    >,
    access: &crate::company_workbench::permission_policy::PermissionAccess,
    ctx: &mut CompanyPermissionContext,
    name: &str,
    arguments: Value,
) -> AgentResult<Value> {
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let output = registry.execute(access, name, ctx, &call, &arguments)?;
    Ok(serde_json::from_str(&output).unwrap())
}

#[test]
fn recruit_then_query_and_update_employee() {
    let (dir, registry, access, mut ctx) = setup();
    let org = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.query",
        json!({"action":"organization"}),
    )
    .unwrap();
    assert_eq!(org["organization"]["departments"][0]["name"], "研发");
    let recruited = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.recruit",
        json!({
            "name": "新员工",
            "direction": "前端工程师",
            "manager_id": "GH-0001",
            "department": "研发",
            "role_ids": ["engineer"],
            "skills": ["rust"]
        }),
    )
    .unwrap();
    assert_eq!(recruited["employee_id"], "GH-0002");
    assert_eq!(recruited["profile"]["name"], "新员工");
    assert_eq!(recruited["profile"]["department"], "研发");
    assert_eq!(recruited["profile"]["skills"], json!(["rust"]));
    assert!(
        skill_store::document_id(dir.path(), "rust")
            .unwrap()
            .is_some(),
        "recruiting with skills must ensure skill documents"
    );
    let listed = DirectoryCompany::open_at(dir.path()).unwrap();
    let employee = listed
        .employees()
        .unwrap()
        .into_iter()
        .find(|employee| employee.id == "GH-0002")
        .unwrap();
    assert_eq!(employee.skill_ids, vec!["rust".to_string()]);
    let audit = ctx.permissions.audit(10).unwrap();
    assert!(
        audit
            .iter()
            .any(|entry| { entry.action == "member.recruit" && entry.target == "GH-0002" })
    );
    let profile = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.query",
        json!({"action":"profile","employee_id":"GH-0002"}),
    )
    .unwrap();
    assert_eq!(profile["profile"]["direction"], "前端工程师");
    assert_eq!(profile["staff"]["manager_id"], "GH-0001");
    let updated = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.update",
        json!({
            "employee_id": "GH-0002",
            "direction": "后端工程师",
            "department": null,
            "skills": ["rust", "go"]
        }),
    )
    .unwrap();
    assert_eq!(updated["profile"]["direction"], "后端工程师");
    assert!(updated["profile"]["department"].is_null());
    assert_eq!(updated["profile"]["skills"], json!(["rust", "go"]));
    assert!(
        ctx.permissions
            .audit(10)
            .unwrap()
            .iter()
            .any(|entry| entry.action == "member.update" && entry.target == "GH-0002")
    );
    // Directory changes persisted to disk.
    let reopened = DirectoryCompany::open_at(dir.path()).unwrap();
    let employees = reopened.employees().unwrap();
    assert!(
        employees
            .iter()
            .any(|employee| employee.id == "GH-0002" && employee.name == "新员工")
    );
}

#[test]
fn recruit_rejects_unknown_department_without_creating_employee() {
    let (dir, registry, access, mut ctx) = setup();
    let error = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.recruit",
        json!({"name":"误入员工","department":"不存在"}),
    )
    .unwrap_err();
    assert!(error.to_string().contains("unknown department"));
    let reopened = DirectoryCompany::open_at(dir.path()).unwrap();
    assert_eq!(reopened.employees().unwrap().len(), 1);
}

#[test]
fn employee_cannot_discover_or_execute_member_manage_tools() {
    let (_dir, registry, _access, mut ctx) = setup();
    call(
        registry.runtime(),
        &_access,
        &mut ctx,
        "company.member.recruit",
        json!({"name":"普通员工","skills":["bash"]}),
    )
    .unwrap();
    let employee_access =
        crate::company_workbench::permission_policy::PermissionAccess::for_employee(
            &ctx.permissions,
            "GH-0002",
        )
        .unwrap();
    let names: Vec<_> = registry
        .resolve(CompanyProfile::Employee, &employee_access)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(names.iter().any(|name| name == "company.member.query"));
    assert!(!names.iter().any(|name| name == "company.member.recruit"));
    assert!(!names.iter().any(|name| name == "company.member.update"));
    assert!(!names.iter().any(|name| name == "company.member.dismiss"));
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    assert!(
        registry
            .runtime()
            .execute(
                &employee_access,
                "company.member.recruit",
                &mut ctx,
                &call,
                &json!({"name":"越权"})
            )
            .is_err()
    );
    assert!(
        registry
            .runtime()
            .execute(
                &employee_access,
                "company.member.dismiss",
                &mut ctx,
                &call,
                &json!({"employee_id":"GH-0001"})
            )
            .is_err()
    );
}

#[test]
fn dismiss_is_soft_preserves_node_blocks_runtime_and_audits() {
    let (dir, registry, access, mut ctx) = setup();
    call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.recruit",
        json!({"name":"待辞退","direction":"测试","skills":["rust"]}),
    )
    .unwrap();
    let dismissed = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.dismiss",
        json!({"employee_id":"GH-0002","reason":"岗位调整"}),
    )
    .unwrap();
    assert_eq!(dismissed["employee_id"], "GH-0002");
    assert_eq!(dismissed["status"], "departed");
    assert_eq!(dismissed["dismissed"], true);
    let directory = DirectoryCompany::open_at(dir.path()).unwrap();
    assert!(
        directory
            .employees()
            .unwrap()
            .iter()
            .all(|employee| employee.id != "GH-0002")
    );
    let snapshot = directory.directory().snapshot().unwrap();
    let node = snapshot
        .employee(&graphite_company_model::EmployeeId::parse("GH-0002").unwrap())
        .unwrap();
    assert_eq!(
        node.profile.status,
        graphite_company_model::EmploymentStatus::Departed
    );
    assert_eq!(node.profile.skills, vec!["rust".to_string()]);
    let departed = call(
        registry.runtime(),
        &access,
        &mut ctx,
        "company.member.query",
        json!({"action":"departed"}),
    )
    .unwrap();
    assert!(
        departed["departed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["employee_id"] == "GH-0002")
    );
    assert!(
        ctx.permissions
            .audit(10)
            .unwrap()
            .iter()
            .any(|entry| entry.action == "member.dismiss" && entry.target == "GH-0002")
    );
    // Cannot dismiss twice, self, or the root boss.
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    assert!(
        registry
            .runtime()
            .execute(
                &access,
                "company.member.dismiss",
                &mut ctx,
                &call,
                &json!({"employee_id":"GH-0002"})
            )
            .is_err()
    );
    assert!(
        registry
            .runtime()
            .execute(
                &access,
                "company.member.dismiss",
                &mut ctx,
                &call,
                &json!({"employee_id":"GH-0001"})
            )
            .is_err()
    );
    assert!(
        CompanyRuntime::open_at(dir.path(), "GH-0002").is_err(),
        "departed employee must not open a company agent runtime"
    );
}

#[test]
fn profile_update_is_atomic_hierarchy_checked_and_supports_display_number() {
    use crate::company_workbench::permission_policy::PermissionAccess;
    use crate::company_workbench::permissions::{LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE};

    let (dir, registry, boss_access, mut ctx) = setup();
    for (name, manager) in [
        ("部门总管", "GH-0001"),
        ("组员", "GH-0002"),
        ("外部员工", "GH-0001"),
    ] {
        call(
            registry.runtime(),
            &boss_access,
            &mut ctx,
            "company.member.recruit",
            json!({
                "name": name,
                "direction": "研发",
                "manager_id": manager,
                "department": "研发",
                "role_ids": ["engineer"],
                "skills": ["rust"]
            }),
        )
        .unwrap();
    }
    ctx.permissions
        .set_employee_level("operator", "GH-0002", LEVEL_DEPARTMENT_HEAD)
        .unwrap();
    ctx.permissions
        .set_employee_level("operator", "GH-0003", LEVEL_EMPLOYEE)
        .unwrap();
    let head_access = PermissionAccess::for_employee(&ctx.permissions, "GH-0002").unwrap();
    ctx.actor = "GH-0002".into();
    let updated = call(
        registry.runtime(),
        &head_access,
        &mut ctx,
        "company.member.update",
        json!({
            "employee_id": "GH-0003",
            "display_number": "GH-0099",
            "name": "组员改名",
            "direction": "后端",
            "department": "研发",
            "skills": ["rust", "go"]
        }),
    )
    .unwrap();
    assert_eq!(updated["profile"]["display_number"], "GH-0099");
    assert_eq!(updated["profile"]["name"], "组员改名");
    assert_eq!(updated["profile"]["direction"], "后端");
    assert_eq!(updated["profile"]["department"], "研发");
    assert_eq!(updated["profile"]["skills"], json!(["rust", "go"]));
    let audit = ctx.permissions.audit(20).unwrap();
    assert!(audit.iter().any(|entry| {
        entry.actor == "GH-0002"
            && entry.action == "member.update"
            && entry.target == "GH-0003"
            && entry
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("display_number=GH-0099"))
    }));

    // L2 self edits, superiors, and employees outside the reporting chain are rejected.
    let self_error = call(
        registry.runtime(),
        &head_access,
        &mut ctx,
        "company.member.update",
        json!({"employee_id": "GH-0002", "name": "改自己"}),
    )
    .unwrap_err()
    .to_string();
    assert!(
        self_error.contains("只有 L3 总智能体可以修改自己的档案"),
        "{self_error}"
    );
    assert!(
        call(
            registry.runtime(),
            &head_access,
            &mut ctx,
            "company.member.update",
            json!({"employee_id": "GH-0001", "name": "改上级"}),
        )
        .is_err()
    );
    assert!(
        call(
            registry.runtime(),
            &head_access,
            &mut ctx,
            "company.member.update",
            json!({"employee_id": "GH-0004", "name": "跨链修改"}),
        )
        .is_err()
    );

    // L3 may update its own profile.
    ctx.actor = "GH-0001".into();
    let own = call(
        registry.runtime(),
        &boss_access,
        &mut ctx,
        "company.member.update",
        json!({"employee_id": "GH-0001", "name": "总智能体改名", "direction": "总控"}),
    )
    .unwrap();
    assert_eq!(own["profile"]["name"], "总智能体改名");
    assert_eq!(own["profile"]["direction"], "总控");
    let audit = ctx.permissions.audit(50).unwrap();
    assert!(audit.iter().any(|entry| {
        entry.actor == "GH-0001"
            && entry.action == "member.update"
            && entry.target == "GH-0001"
            && entry.capability.as_deref() == Some("company.member.update")
    }));

    // Display numbers must stay unique among active employees.
    assert!(
        call(
            registry.runtime(),
            &boss_access,
            &mut ctx,
            "company.member.update",
            json!({"employee_id": "GH-0002", "display_number": "GH-0099"}),
        )
        .unwrap_err()
        .to_string()
        .contains("已被在职员工 GH-0003 使用")
    );
    let _ = dir;
}
