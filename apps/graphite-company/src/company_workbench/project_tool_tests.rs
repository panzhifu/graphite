use super::*;
use crate::company_workbench::company_tools::{CompanyProfile, CompanyRuntime};
use crate::company_workbench::permission_policy::PermissionAccess;
use crate::company_workbench::permissions::{
    CompanyPermissions, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE,
};
use pg_employee::directory::EmployeeDirectory;
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use pg_tool_runtime::ToolRegistry;
use serde_json::json;

fn setup() -> (
    tempfile::TempDir,
    std::sync::Arc<crate::company_workbench::company_tools::CompanyToolRegistry>,
    CompanyPermissionContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    company
        .add_trial(&StaffEdit {
            name: "总智能体".into(),
            direction: "管理".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    drop(company);
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    let CompanyRuntime {
        profile: _,
        access: _,
        context,
        registry,
        level: _,
    } = runtime;
    (dir, registry, context)
}

fn call(
    registry: &ToolRegistry<CompanyPermissionContext, PermissionAccess>,
    access: &PermissionAccess,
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
fn project_nodes_are_registered_updated_archived_and_deleted_as_tools() {
    let (dir, registry, mut ctx) = setup();
    let boss = PermissionAccess::for_employee(&ctx.permissions, "GH-0001").unwrap();
    let root = dir.path().join("real-project");
    std::fs::create_dir(&root).unwrap();
    let created = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.register",
        json!({
            "name": "真实项目",
            "root_path": root.to_string_lossy(),
            "description": "演示项目目录",
            "priority": "high"
        }),
    )
    .unwrap();
    assert_eq!(created["project_id"], "PRJ-0001");
    assert_eq!(created["project"]["status"], "active");
    assert_eq!(created["project"]["priority"], "high");

    let listed = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.query",
        json!({"action":"list"}),
    )
    .unwrap();
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["projects"][0]["name"], "真实项目");

    let updated = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.update",
        json!({"project_id":"PRJ-0001","name":"真实项目更新","description":"新说明","priority":"urgent"}),
    )
    .unwrap();
    assert_eq!(updated["project"]["name"], "真实项目更新");
    assert_eq!(updated["project"]["description"], "新说明");
    assert_eq!(updated["project"]["priority"], "urgent");

    let archived = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.archive",
        json!({"action":"archive","project_id":"PRJ-0001"}),
    )
    .unwrap();
    assert_eq!(archived["project"]["status"], "archived");
    let restored = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.archive",
        json!({"action":"restore","project_id":"PRJ-0001"}),
    )
    .unwrap();
    assert_eq!(restored["project"]["status"], "active");

    let deleted = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.delete",
        json!({"project_id":"PRJ-0001"}),
    )
    .unwrap();
    assert_eq!(deleted["status"], "deleted");
    let listed = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.query",
        json!({"action":"list"}),
    )
    .unwrap();
    assert_eq!(listed["count"], 0);
    assert!(
        root.is_dir(),
        "deleting a node must never delete the real directory"
    );

    let audit = ctx.permissions.audit(20).unwrap();
    for action in [
        "project.create",
        "project.update",
        "project.archive",
        "project.restore",
        "project.delete",
    ] {
        assert!(
            audit.iter().any(|entry| entry.action == action),
            "missing audit {action}"
        );
    }
}

#[test]
fn register_creates_missing_directory_only_when_requested() {
    let (dir, registry, mut ctx) = setup();
    let boss = PermissionAccess::for_employee(&ctx.permissions, "GH-0001").unwrap();
    let missing = dir.path().join("nested").join("new-project");
    let error = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.register",
        json!({
            "name": "新建项目",
            "root_path": missing.to_string_lossy(),
        }),
    )
    .unwrap_err();
    assert!(!missing.exists());
    assert!(error.to_string().contains("不存在"));
    let created = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.project.register",
        json!({
            "name": "新建项目",
            "root_path": missing.to_string_lossy(),
            "create_dir": true,
            "description": "由智能体创建"
        }),
    )
    .unwrap();
    assert_eq!(created["project_id"], "PRJ-0001");
    assert!(missing.is_dir());
}

#[test]
fn project_tools_follow_profile_capabilities_and_risks() {
    let (dir, registry, _ctx) = setup();
    let employee = CompanyRuntime::open_at(dir.path(), "GH-0099").unwrap();
    let specs = registry.specs();
    let delete = specs
        .iter()
        .find(|spec| spec.name == "company.project.delete")
        .unwrap();
    assert_eq!(delete.risk, pg_agent_core::ToolRisk::Destructive);
    let clone = specs
        .iter()
        .find(|spec| spec.name == "company.project.clone")
        .unwrap();
    assert_eq!(clone.risk, pg_agent_core::ToolRisk::Network);
    let employee_names: Vec<_> = employee
        .registry
        .resolve(CompanyProfile::Employee, &employee.access)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.project.query")
    );
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.project.register")
    );
    let boss = PermissionAccess::for_employee(&_ctx.permissions, "GH-0001").unwrap();
    let head = PermissionAccess::for_employee(&_ctx.permissions, "GH-0001").unwrap();
    assert!(
        registry
            .resolve(CompanyProfile::Boss, &boss)
            .specs()
            .iter()
            .any(|spec| spec.name == "company.project.register")
    );
    assert!(
        registry
            .resolve(CompanyProfile::DepartmentHead, &head)
            .specs()
            .iter()
            .any(|spec| spec.name == "company.project.update")
    );
    let _ = (
        LEVEL_BOSS,
        LEVEL_DEPARTMENT_HEAD,
        LEVEL_EMPLOYEE,
        CompanyPermissions::in_memory(),
    );
}
