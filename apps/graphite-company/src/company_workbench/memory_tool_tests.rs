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
    company
        .add_trial(&StaffEdit {
            name: "部门总管".into(),
            direction: "研发".into(),
            acting: None,
            manager_id: Some("GH-0001".into()),
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    company
        .add_trial(&StaffEdit {
            name: "员工".into(),
            direction: "开发".into(),
            acting: None,
            manager_id: Some("GH-0002".into()),
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    drop(company);
    let mut permissions =
        CompanyPermissions::open(&dir.path().join("agent-company/agent_company.db")).unwrap();
    permissions
        .set_employee_level("operator", "GH-0001", LEVEL_BOSS)
        .unwrap();
    permissions
        .set_employee_level("operator", "GH-0002", LEVEL_DEPARTMENT_HEAD)
        .unwrap();
    permissions
        .set_employee_level("operator", "GH-0003", LEVEL_EMPLOYEE)
        .unwrap();
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0003").unwrap();
    let CompanyRuntime {
        profile: _,
        access: _,
        context,
        registry,
        level: _,
    } = runtime;
    // Reopen context actor to the tested employee while keeping boss level on GH-0001.
    let mut context = context;
    context.permissions = permissions;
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
fn employee_proposes_pending_memory_and_supervisor_verifies() {
    let (dir, registry, mut ctx) = setup();
    let employee = PermissionAccess::for_employee(&ctx.permissions, "GH-0003").unwrap();
    let proposed = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.memory.propose",
        json!({
            "project": "graphite",
            "module": "渲染",
            "summary": "缓存文本布局",
            "evidence": "性能测试"
        }),
    )
    .unwrap();
    let id = proposed["memory_id"].as_i64().unwrap();
    assert_eq!(proposed["status"], "pending");

    let found = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.memory.query",
        json!({"action":"search","status":"pending"}),
    )
    .unwrap();
    assert_eq!(found["count"], 1);
    let verified = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.memory.query",
        json!({"action":"search","query":"渲染"}),
    )
    .unwrap();
    assert_eq!(verified["count"], 0, "pending memory must not be recalled");

    // Employee cannot self-verify.
    let self_review = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.memory.review",
        json!({"employee_id":"GH-0003","memory_id":id}),
    );
    assert!(self_review.is_err());

    // Supervisor can verify a subordinate's pending memory.
    ctx.actor = "GH-0002".into();
    let supervisor = PermissionAccess::for_employee(&ctx.permissions, "GH-0002").unwrap();
    let reviewed = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.review",
        json!({"employee_id":"GH-0003","memory_id":id}),
    )
    .unwrap();
    assert_eq!(reviewed["status"], "verified");
    let audit = ctx.permissions.audit(10).unwrap();
    assert!(audit.iter().any(|entry| entry.action == "memory.propose"));
    assert!(audit.iter().any(|entry| entry.action == "memory.verify"));
    let _ = dir;
}

#[test]
fn query_uses_ranked_knowledge_and_blocks_cross_employee_reads() {
    let (_dir, registry, mut ctx) = setup();
    let company = DirectoryCompany::open_at(&ctx.workspace.config_root).unwrap();
    for (project, module, summary, evidence) in [
        ("graphite", "前端", "使用 GPUI 渲染节点", "证据一"),
        ("graphite", "数据库", "使用 SQLite 迁移任务", "证据二"),
    ] {
        let id = company
            .remember("GH-0001", project, module, summary, evidence)
            .unwrap();
        company.verify_memory("GH-0001", id).unwrap();
    }
    ctx.actor = "GH-0001".into();
    let boss = PermissionAccess::for_employee(&ctx.permissions, "GH-0001").unwrap();
    let found = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.memory.query",
        json!({"action":"search","query":"前端渲染"}),
    )
    .unwrap();
    assert_eq!(found["count"], 1);
    assert_eq!(found["memories"][0]["module"], "前端");
    assert!(found["memories"][0]["score"].as_i64().unwrap() > 0);

    // Reviewing requires subordination; plain employee cannot read others.
    ctx.actor = "GH-0003".into();
    let employee = PermissionAccess::for_employee(&ctx.permissions, "GH-0003").unwrap();
    assert!(
        call(
            registry.runtime(),
            &employee,
            &mut ctx,
            "company.memory.query",
            json!({"action":"search","employee_id":"GH-0001"}),
        )
        .is_err()
    );

    // A department head cannot read or verify an employee outside their chain.
    ctx.actor = "GH-0002".into();
    let supervisor = PermissionAccess::for_employee(&ctx.permissions, "GH-0002").unwrap();
    assert!(
        call(
            registry.runtime(),
            &supervisor,
            &mut ctx,
            "company.memory.query",
            json!({"action":"search","employee_id":"GH-0001"}),
        )
        .is_err()
    );
    let id = company
        .remember("GH-0001", "graphite", "前端", "总智能体待核实", "证据三")
        .unwrap();
    assert!(
        call(
            registry.runtime(),
            &supervisor,
            &mut ctx,
            "company.memory.review",
            json!({"employee_id":"GH-0001","memory_id":id}),
        )
        .is_err()
    );
}

#[test]
fn registry_limits_memory_tools_by_capability_and_profile() {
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
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    let names: Vec<_> = runtime
        .registry
        .resolve(runtime.profile, &runtime.access)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(names.iter().any(|name| name == "company.memory.query"));
    assert!(names.iter().any(|name| name == "company.memory.propose"));
    assert!(names.iter().any(|name| name == "company.memory.review"));
    assert!(names.iter().any(|name| name == "company.memory.supersede"));
    assert!(names.iter().any(|name| name == "company.memory.disable"));
    assert!(names.iter().any(|name| name == "company.memory.forget"));
    assert!(names.iter().any(|name| name == "company.memory.archive"));
    let employee = CompanyRuntime::open_at(dir.path(), "GH-0099").unwrap();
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
            .any(|name| name == "company.memory.query")
    );
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.memory.propose")
    );
    for destructive in [
        "company.memory.review",
        "company.memory.supersede",
        "company.memory.disable",
        "company.memory.forget",
        "company.memory.archive",
    ] {
        assert!(!employee_names.iter().any(|name| name == destructive));
    }
    assert_eq!(employee.profile, CompanyProfile::Employee);
    let _ = LEVEL_BOSS;
}

#[test]
fn destructive_memory_tools_are_audited_and_guarded() {
    use pg_agent_core::ToolRisk;

    let (_dir, registry, mut ctx) = setup();
    let specs = registry.specs();
    for name in [
        "company.memory.supersede",
        "company.memory.disable",
        "company.memory.forget",
        "company.memory.archive",
    ] {
        let spec = specs
            .iter()
            .find(|spec| spec.name == name)
            .unwrap_or_else(|| panic!("missing tool {name}"));
        assert_eq!(spec.risk, ToolRisk::Destructive, "{name}");
    }

    let company = DirectoryCompany::open_at(&ctx.workspace.config_root).unwrap();
    let old = company
        .remember("GH-0003", "graphite", "渲染", "旧结论", "证据一")
        .unwrap();
    company.verify_memory("GH-0003", old).unwrap();
    let new = company
        .remember("GH-0003", "graphite", "渲染", "新结论", "证据二")
        .unwrap();
    company.verify_memory("GH-0003", new).unwrap();

    ctx.actor = "GH-0002".into();
    let supervisor = PermissionAccess::for_employee(&ctx.permissions, "GH-0002").unwrap();
    let head_names: Vec<_> = registry
        .resolve(CompanyProfile::DepartmentHead, &supervisor)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(
        head_names
            .iter()
            .any(|name| name == "company.memory.supersede")
    );
    assert!(
        head_names
            .iter()
            .any(|name| name == "company.memory.disable")
    );
    assert!(
        head_names
            .iter()
            .any(|name| name == "company.memory.forget")
    );
    assert!(
        !head_names
            .iter()
            .any(|name| name == "company.memory.archive")
    );

    let superseded = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.supersede",
        json!({"employee_id":"GH-0003","old_memory_id":old,"new_memory_id":new}),
    )
    .unwrap();
    assert_eq!(superseded["status"], "superseded");
    assert_eq!(company.find_memory(old).unwrap().status, "superseded");

    let disabled = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.disable",
        json!({"action":"disable","employee_id":"GH-0003","memory_id":new}),
    )
    .unwrap();
    assert_eq!(disabled["status"], "disabled");
    let verified = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.query",
        json!({"action":"search","employee_id":"GH-0003","status":"verified"}),
    )
    .unwrap();
    assert_eq!(verified["count"], 0);
    let hidden = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.query",
        json!({"action":"search","employee_id":"GH-0003","status":"disabled"}),
    )
    .unwrap();
    assert_eq!(hidden["count"], 1);
    let enabled = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.disable",
        json!({"action":"enable","employee_id":"GH-0003","memory_id":new}),
    )
    .unwrap();
    assert_eq!(enabled["status"], "verified");

    let forgotten = call(
        registry.runtime(),
        &supervisor,
        &mut ctx,
        "company.memory.forget",
        json!({"employee_id":"GH-0003","memory_id":new}),
    )
    .unwrap();
    assert_eq!(forgotten["status"], "forgotten");
    assert!(company.find_memory(new).is_err());

    assert!(
        call(
            registry.runtime(),
            &supervisor,
            &mut ctx,
            "company.memory.archive",
            json!({"action":"archive","project":"legacy"}),
        )
        .is_err(),
        "department head must not archive company-wide projects"
    );

    let legacy = company
        .remember("GH-0003", "legacy", "模块", "遗留结论", "证据三")
        .unwrap();
    company.verify_memory("GH-0003", legacy).unwrap();
    ctx.actor = "GH-0001".into();
    let boss = PermissionAccess::for_employee(&ctx.permissions, "GH-0001").unwrap();
    let archived = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.memory.archive",
        json!({"action":"archive","project":"legacy"}),
    )
    .unwrap();
    assert_eq!(archived["affected"], 1);
    let restored = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.memory.archive",
        json!({"action":"restore","project":"legacy"}),
    )
    .unwrap();
    assert_eq!(restored["affected"], 1);
    call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.memory.archive",
        json!({"action":"archive","project":"legacy"}),
    )
    .unwrap();
    let purged = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.memory.archive",
        json!({"action":"purge","project":"legacy"}),
    )
    .unwrap();
    assert_eq!(purged["affected"], 1);
    assert!(company.find_memory(legacy).is_err());

    let audit = ctx.permissions.audit(50).unwrap();
    for action in [
        "memory.supersede",
        "memory.disable",
        "memory.enable",
        "memory.forget",
        "memory.query",
        "memory.archive",
        "memory.restore",
        "memory.purge",
    ] {
        assert!(
            audit.iter().any(|entry| entry.action == action),
            "missing audit action {action}"
        );
    }
}

#[test]
fn destructive_memory_tool_waits_for_approval_in_agent_loop() {
    use pg_agent_core::{
        AgentLoop, DenyAllApproval, MockModelAdapter, ModelResponse, PermissionMode, Session,
        SessionEvent, SessionId,
    };

    let (dir, registry, mut ctx) = setup();
    let company = DirectoryCompany::open_at(&ctx.workspace.config_root).unwrap();
    let memory = company
        .remember("GH-0003", "graphite", "渲染", "不应被未批准删除", "证据")
        .unwrap();
    company.verify_memory("GH-0003", memory).unwrap();
    ctx.actor = "GH-0002".into();
    let access = PermissionAccess::for_employee(&ctx.permissions, "GH-0002").unwrap();
    let dispatcher = registry.dispatcher(CompanyProfile::DepartmentHead, access, ctx);
    let adapter = MockModelAdapter::new();
    adapter.push_response(ModelResponse::tool_call(
        "company.memory.forget",
        json!({"employee_id":"GH-0003","memory_id":memory}),
    ));
    adapter.push_response(ModelResponse::text("完成"));
    let agent = AgentLoop::new(Box::new(adapter), dispatcher)
        .with_step_limit(Some(4))
        .with_permission(PermissionMode::Trust)
        .with_approval(Box::new(DenyAllApproval));
    let mut session = Session::new(SessionId::new("memory-approval"));
    agent.run_turn(&mut session, "删除这条记忆").unwrap();
    let denied = session.events().any(|event| {
        matches!(
            event,
            SessionEvent::ToolResult { name, ok: false, .. } if name == "company.memory.forget"
        )
    });
    assert!(
        denied,
        "destructive tool must ask and be denied without approval"
    );
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    assert_eq!(
        company.find_memory(memory).unwrap().summary,
        "不应被未批准删除"
    );
}
