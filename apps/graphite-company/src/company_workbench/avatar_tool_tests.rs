use super::*;
use crate::company_workbench::company_tools::{CompanyRuntime, CompanyToolRegistry};
use crate::company_workbench::permission_policy::PermissionAccess;
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use pg_tool_runtime::ToolRegistry;
use std::sync::Arc;

fn recipe(employee_id: &str) -> Value {
    json!({
        "schema_version": 2,
        "employee_id": employee_id,
        "title": "测试形象",
        "intent": "一个测试形象",
        "parts": [
            {"kind":"ellipsoid","name":"body","color":"#B02A2A","radii":[0.8,1.0,0.7],"metallic":0.1,"roughness":0.4},
            {"kind":"prism","name":"crown","color":"#E6B84A","center":[0,1.1,0],"radii":[0.35,0.25,0.15],"sides":6,"metallic":0.8,"roughness":0.2}
        ]
    })
}

fn setup() -> (
    tempfile::TempDir,
    Arc<CompanyToolRegistry>,
    CompanyPermissionContext,
    PermissionAccess,
) {
    let dir = tempfile::tempdir().unwrap();
    let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    company
        .add_trial(&StaffEdit {
            name: "小蓝总".into(),
            direction: "管理".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    company
        .add_trial(&StaffEdit {
            name: "员工".into(),
            direction: "设计".into(),
            acting: None,
            manager_id: Some("GH-0001".into()),
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    drop(company);
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0002").unwrap();
    let CompanyRuntime {
        profile: _,
        access: _,
        context,
        registry,
        level: _,
    } = runtime;
    let employee = PermissionAccess::for_employee(&context.permissions, "GH-0002").unwrap();
    (dir, registry, context, employee)
}

fn call(
    registry: &ToolRegistry<CompanyPermissionContext, PermissionAccess>,
    access: &PermissionAccess,
    ctx: &mut CompanyPermissionContext,
    name: &str,
    arguments: Value,
) -> AgentResult<Value> {
    let token = pg_agent_core::CancellationToken::default();
    let call = pg_tool_runtime::ToolCall::new("s", "c", &token);
    let output = registry.execute(access, name, ctx, &call, &arguments)?;
    Ok(serde_json::from_str(&output).unwrap())
}

#[test]
fn eval_preview_save_and_read_store_recipe() {
    let (dir, registry, mut ctx, employee) = setup();
    let input = recipe("GH-0002");
    let evaluated = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.eval",
        json!({"recipe": input}),
    )
    .unwrap();
    assert_eq!(evaluated["ok"], true);
    assert_eq!(
        evaluated["diagnostics"]["parts"].as_array().unwrap().len(),
        2
    );

    let preview = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.preview",
        json!({"recipe": input, "angle_deg": 30, "side": 128}),
    )
    .unwrap();
    assert_eq!(preview["ok"], true);
    let path = preview["preview_path"].as_str().unwrap();
    assert!(std::path::Path::new(path).is_file());

    let saved = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.save",
        json!({"recipe": input}),
    )
    .unwrap();
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["recipe_version"], 1);
    assert_eq!(saved["title"], "测试形象");

    let directory = EmployeeDirectory::open_at(dir.path()).unwrap();
    let id = graphite_company_model::EmployeeId::parse("GH-0002").unwrap();
    let bytes = directory.avatar_bytes(&id).unwrap();
    let model = pg_employee::Model::from_glb(&bytes, "GH-0002").unwrap();
    assert_eq!(model.title(), "测试形象");
    assert!(model.scene().parts[0].material.metallic > 0.09);
    let read = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.read",
        json!({}),
    )
    .unwrap();
    assert_eq!(read["has_recipe"], true);
    assert_eq!(read["recipe_version"], 1);
    assert_eq!(read["recipe"]["title"], "测试形象");

    let saved_again = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.save",
        json!({"recipe": input}),
    )
    .unwrap();
    assert_eq!(saved_again["recipe_version"], 2);
    let rollback = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.rollback",
        json!({"version": 1}),
    )
    .unwrap();
    assert_eq!(rollback["recipe_version"], 3);
    assert_eq!(rollback["rolled_back_from"], 1);
    let read = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.read",
        json!({}),
    )
    .unwrap();
    assert_eq!(read["history"].as_array().unwrap().len(), 3);
    let audit = ctx.permissions.audit(20).unwrap();
    assert!(audit.iter().any(|entry| entry.action == "avatar.save"));
    assert!(audit.iter().any(|entry| entry.action == "avatar.rollback"));
}

#[test]
fn invalid_recipe_and_cross_employee_edit_are_guarded() {
    let (_dir, registry, mut ctx, employee) = setup();
    let invalid = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.eval",
        json!({"recipe": {"schema_version": 2, "employee_id": "GH-0002", "title":"x", "intent":"y", "parts": []}}),
    )
    .unwrap();
    assert_eq!(invalid["ok"], false);
    let other = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.save",
        json!({"recipe": recipe("GH-0001"), "employee_id": "GH-0001"}),
    );
    assert!(other.is_err());
    let spec = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.avatar.spec",
        json!({"topic":"workflow"}),
    )
    .unwrap();
    assert!(
        spec["spec"]
            .as_str()
            .unwrap()
            .contains("company.avatar.save")
    );
}
