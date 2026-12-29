use super::*;
use crate::company_workbench::permission_policy::{
    OrgDepartment, OrgMember, OrganizationPolicy, set_employee_level,
};
use crate::company_workbench::permissions::{
    CompanyPermissions, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE,
};
use serde_json::json;

fn org() -> OrganizationPolicy {
    OrganizationPolicy::new()
        .with_departments([OrgDepartment {
            id: 1,
            parent_id: None,
        }])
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
        ])
        .with_supervisors([(1, "GH-0002".to_owned())])
}

fn setup() -> (
    Arc<CompanyToolRegistry>,
    CompanyPermissions,
    OrganizationPolicy,
) {
    let mut permissions = CompanyPermissions::in_memory().unwrap();
    let org = org();
    set_employee_level(&mut permissions, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap();
    set_employee_level(
        &mut permissions,
        &org,
        "operator",
        "GH-0002",
        LEVEL_DEPARTMENT_HEAD,
    )
    .unwrap();
    set_employee_level(
        &mut permissions,
        &org,
        "operator",
        "GH-0003",
        LEVEL_EMPLOYEE,
    )
    .unwrap();
    (Arc::new(CompanyToolRegistry::new()), permissions, org)
}

fn access(permissions: &CompanyPermissions, employee: &str) -> PermissionAccess {
    PermissionAccess::for_employee(permissions, employee).unwrap()
}

#[test]
fn profiles_filter_tools_and_capabilities() {
    let (registry, permissions, _org) = setup();
    let boss = access(&permissions, "GH-0001");
    let head = access(&permissions, "GH-0002");
    let employee = access(&permissions, "GH-0003");
    let boss_names: Vec<_> = registry
        .discover(CompanyProfile::Boss, &boss)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(boss_names.iter().any(|name| name == "company.permission"));
    assert!(boss_names.iter().any(|name| name == "developer.shell"));
    assert!(boss_names.iter().any(|name| name == "developer.worktree"));
    assert!(
        boss_names
            .iter()
            .any(|name| name == "company.task.pull_request")
    );
    assert!(
        boss_names
            .iter()
            .any(|name| name == "company.project.clone")
    );
    assert!(boss_names.iter().any(|name| name == "company.github.query"));
    assert!(boss_names.iter().any(|name| name == "company.github.write"));
    let head_names: Vec<_> = registry
        .discover(CompanyProfile::DepartmentHead, &head)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(head_names.iter().any(|name| name == "company.permission"));
    assert!(head_names.iter().any(|name| name == "company.task.create"));
    assert!(
        head_names
            .iter()
            .any(|name| name == "company.task.pull_request")
    );
    assert!(head_names.iter().any(|name| name == "company.github.query"));
    assert!(head_names.iter().any(|name| name == "company.github.write"));
    assert!(
        head_names
            .iter()
            .any(|name| name == "company.document.delete")
    );
    assert!(!head_names.iter().any(|name| name == "developer.shell"));
    let employee_names: Vec<_> = registry
        .discover(CompanyProfile::Employee, &employee)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.task.query")
    );
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.document.query")
    );
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.document.update")
    );
    assert!(
        !employee_names
            .iter()
            .any(|name| name == "company.task.create")
    );
    assert!(
        !employee_names
            .iter()
            .any(|name| name == "company.task.pull_request")
    );
    assert!(
        employee_names
            .iter()
            .any(|name| name == "company.github.query")
    );
    assert!(
        !employee_names
            .iter()
            .any(|name| name == "company.github.write")
    );
    assert!(
        !employee_names
            .iter()
            .any(|name| name == "company.document.delete")
    );
    assert!(
        !employee_names
            .iter()
            .any(|name| name == "company.permission")
    );
    // Profile ceiling prevents an employee override from exposing permission tools.
    let mut elevated = employee.clone();
    elevated
        .capabilities
        .insert(ToolCapability::parse("company.permission.grant_department").unwrap());
    assert!(
        !registry
            .discover(CompanyProfile::Employee, &elevated)
            .iter()
            .any(|s| s.name == "company.permission")
    );
    let operator = PermissionAccess::operator();
    let workspace = registry.discover(CompanyProfile::WorkspaceAgent, &operator);
    assert!(workspace.iter().any(|s| s.name == "developer.shell"));
    assert!(!workspace.iter().any(|s| s.name == "company.permission"));
    for profile in CompanyProfile::ALL {
        for spec in registry.discover(profile, &boss) {
            assert!(!is_subagent_tool(&spec.name));
        }
    }
}

#[test]
fn dispatcher_executes_permission_tool_as_boss_and_rejects_mismatched_actor() {
    let (registry, permissions, org) = setup();
    let boss = access(&permissions, "GH-0001");
    let mut ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org,
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let token = CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let output = registry
        .execute(
            CompanyProfile::Boss,
            &boss,
            "company.permission",
            &mut ctx,
            &call,
            &json!({"action":"set_level","employee":"GH-0003","level":2}),
        )
        .unwrap();
    assert!(output.contains("updated"));
    let employee_bad = access(&ctx.permissions, "GH-0003");
    let mismatch = registry.execute(
        CompanyProfile::Boss,
        &employee_bad,
        "company.permission",
        &mut ctx,
        &call,
        &json!({"action":"list_levels"}),
    );
    assert!(mismatch.is_err());
    let dispatcher = registry.dispatcher(CompanyProfile::Boss, boss.clone(), ctx);
    assert!(
        dispatcher
            .specs()
            .iter()
            .any(|s| s.name == "company.permission")
    );
    assert!(dispatcher.allows("company.permission", &json!({"action":"list_levels"})));
    assert!(!dispatcher.allows("unknown.tool", &json!({})));
}

#[test]
fn runtime_bootstraps_boss_and_selects_profile_by_level() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    assert_eq!(runtime.profile, CompanyProfile::Boss);
    assert_eq!(runtime.level, LEVEL_BOSS);
    assert!(
        runtime
            .access
            .allows(&ToolCapability::parse("company.permission.grant_department").unwrap())
    );
    let dispatcher = runtime.into_dispatcher();
    assert!(
        dispatcher
            .specs()
            .iter()
            .any(|s| s.name == "company.permission")
    );

    let employee = CompanyRuntime::open_at(dir.path(), "GH-0099").unwrap();
    assert_eq!(employee.profile, CompanyProfile::Employee);
    assert_eq!(employee.level, LEVEL_EMPLOYEE);
    let employee_specs = employee
        .registry
        .discover(employee.profile, &employee.access);
    assert!(
        employee_specs
            .iter()
            .any(|s| s.name == "company.task.query")
    );
    assert!(
        employee_specs
            .iter()
            .any(|s| s.name == "company.document.query")
    );
    assert!(
        !employee_specs
            .iter()
            .any(|s| s.name == "company.permission")
    );
    assert!(!employee_specs.iter().any(|s| s.name == "developer.shell"));
}

#[test]
fn gh_0000_uses_id_as_initial_name_and_other_employees_stay_employee() {
    let dir = tempfile::tempdir().unwrap();
    crate::company_workbench::company_tools::ensure_default_boss(dir.path()).unwrap();
    let directory = EmployeeDirectory::open_at(dir.path()).unwrap();
    let snapshot = directory.snapshot().unwrap();
    let boss_id = graphite_company_model::EmployeeId::parse("GH-0000").unwrap();
    let boss_node = snapshot.employee(&boss_id).unwrap();
    assert_eq!(boss_node.profile.name, "GH-0000");
    assert_eq!(boss_node.profile.display_number, "GH-0000");
    assert_eq!(
        boss_node.profile.status,
        graphite_company_model::EmploymentStatus::Active
    );
    assert_eq!(
        CompanyPermissions::open(&dir.path().join("agent-company").join("agent_company.db"))
            .unwrap()
            .employee_level("GH-0000")
            .unwrap(),
        Some(LEVEL_BOSS)
    );
    crate::company_workbench::company_tools::ensure_default_boss(dir.path()).unwrap();
    assert_eq!(
        EmployeeDirectory::open_at(dir.path())
            .unwrap()
            .snapshot()
            .unwrap()
            .employees
            .len(),
        1
    );

    let boss = CompanyRuntime::open_at(dir.path(), "GH-0000").unwrap();
    assert_eq!(boss.level, LEVEL_BOSS);
    assert_eq!(boss.profile, CompanyProfile::Boss);
    let employee = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    assert_eq!(employee.level, LEVEL_EMPLOYEE);
}

#[test]
fn agent_loop_runs_boss_permission_tool_and_denies_employee_tool_calls() {
    use pg_agent_core::{
        AgentLoop, MockModelAdapter, ModelResponse, PermissionMode, Session, SessionEvent,
        SessionId,
    };

    let dir = tempfile::tempdir().unwrap();
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    let adapter = MockModelAdapter::new();
    adapter.push_response(ModelResponse::tool_call(
        "company.permission",
        json!({"action":"list_levels"}),
    ));
    adapter.push_response(ModelResponse::text("完成"));
    let agent = AgentLoop::new(Box::new(adapter), runtime.into_dispatcher())
        .with_step_limit(Some(4))
        .with_permission(PermissionMode::Trust);
    let mut session = Session::new(SessionId::generate());
    agent.run_turn(&mut session, "查看权限等级").unwrap();
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolResult { name, ok: true, output, .. }
            if name == "company.permission" && output.contains("levels")
    )));

    let employee = CompanyRuntime::open_at(dir.path(), "GH-0099").unwrap();
    let adapter = MockModelAdapter::new();
    adapter.push_response(ModelResponse::tool_call(
        "company.permission",
        json!({"action":"list_levels"}),
    ));
    adapter.push_response(ModelResponse::text("完成"));
    let agent = AgentLoop::new(Box::new(adapter), employee.into_dispatcher())
        .with_step_limit(Some(4))
        .with_permission(PermissionMode::Trust);
    let mut session = Session::new(SessionId::generate());
    let _ = agent.run_turn(&mut session, "尝试提权");
    let result = session.events().find_map(|event| match event {
        SessionEvent::ToolResult {
            name, ok, output, ..
        } if name == "company.permission" => Some((*ok, output.clone())),
        _ => None,
    });
    // The tool is not in the employee's tool specs; AgentLoop returns a
    // structured denial and the model can continue.
    if let Some((ok, output)) = result {
        assert!(
            !ok,
            "employee must not execute company.permission: {output}"
        );
    }
}

#[test]
fn execution_rechecks_live_capabilities_after_revocation() {
    let (registry, permissions, org) = setup();
    let boss = access(&permissions, "GH-0001");
    let mut ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org,
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    ctx.permissions
        .set_override(
            "operator",
            "GH-0001",
            "company.permission.grant_department",
            crate::company_workbench::permissions::OverrideEffect::Revoke,
        )
        .unwrap();
    let token = CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let result = registry.execute(
        CompanyProfile::Boss,
        &boss,
        "company.permission",
        &mut ctx,
        &call,
        &json!({"action":"list_levels"}),
    );
    assert!(
        result.is_err(),
        "stale access snapshot must not authorize execution"
    );
}

#[test]
fn employee_capabilities_enable_reads_and_own_updates_but_not_task_create_or_doc_delete() {
    let (registry, permissions, _org) = setup();
    let employee = access(&permissions, "GH-0003");
    assert!(registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.task.query",
        &json!({})
    ));
    assert!(registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.task.update",
        &json!({})
    ));
    assert!(registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.document.query",
        &json!({})
    ));
    assert!(registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.document.update",
        &json!({})
    ));
    assert!(!registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.task.create",
        &json!({})
    ));
    assert!(!registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.task.assign",
        &json!({})
    ));
    assert!(!registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.task.review",
        &json!({})
    ));
    assert!(!registry.allows(
        CompanyProfile::Employee,
        &employee,
        "company.document.delete",
        &json!({})
    ));
    let head = access(&permissions, "GH-0002");
    assert!(registry.allows(
        CompanyProfile::DepartmentHead,
        &head,
        "company.task.create",
        &json!({})
    ));
    assert!(registry.allows(
        CompanyProfile::DepartmentHead,
        &head,
        "company.task.review",
        &json!({})
    ));
    assert!(registry.allows(
        CompanyProfile::DepartmentHead,
        &head,
        "company.document.delete",
        &json!({})
    ));
}

#[test]
fn workspace_agent_resolves_developer_tools_with_operator_access() {
    let (registry, _permissions, _org) = setup();
    let operator = PermissionAccess::operator();
    let resolved = registry.resolve(CompanyProfile::WorkspaceAgent, &operator);
    assert!(resolved.contains("developer.shell"));
    assert!(!resolved.contains("company.permission"));
}

#[test]
fn standard_tool_mode_hides_low_frequency_admin_tools() {
    let (_registry, permissions, _org) = setup();
    let boss = access(&permissions, "GH-0001");
    let standard = CompanyToolRegistry::with_mode(CompanyToolMode::Standard);
    let names: Vec<String> = standard
        .discover(CompanyProfile::Boss, &boss)
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(names.iter().any(|name| name == "developer.shell"));
    assert!(names.iter().any(|name| name == "company.project.query"));
    assert!(names.iter().any(|name| name == "company.task.query"));
    assert!(names.iter().any(|name| name == "company.permission"));
    assert!(names.iter().any(|name| name == "company.skill.load"));
    assert!(names.iter().any(|name| name == "company.tool.search"));
    assert!(!names.iter().any(|name| name == "company.github.query"));
    assert!(!names.iter().any(|name| name == "company.memory.query"));
    assert!(!names.iter().any(|name| name == "company.project.register"));
    assert!(!names.iter().any(|name| name.starts_with("company.avatar.")));
    assert!(!names.iter().any(|name| name.starts_with("company.member.")));
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("company.message."))
    );
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("developer.terminal."))
    );
    assert!(!names.iter().any(|name| name == "company.memory.review"));

    let full: Vec<String> = CompanyToolRegistry::new()
        .discover(CompanyProfile::Boss, &boss)
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(full.iter().any(|name| name == "company.member.query"));
    assert!(full.iter().any(|name| name == "developer.terminal.open"));
    assert!(full.iter().any(|name| name == "company.memory.review"));
    assert!(full.iter().any(|name| name == "company.github.query"));
    assert!(!full.iter().any(|name| name == "company.tool.search"));
}

#[test]
fn loaded_deferred_tools_persist_across_turns_and_dispatchers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("agent_company.db");
    let mut permissions = CompanyPermissions::open(&db).unwrap();
    let org = org();
    set_employee_level(&mut permissions, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap();
    let access = PermissionAccess::for_employee(&permissions, "GH-0001").unwrap();
    let standard = Arc::new(CompanyToolRegistry::with_mode(CompanyToolMode::Standard));
    let ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org: org.clone(),
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let first_turn = standard.dispatcher(CompanyProfile::Boss, access, ctx);
    let loaded = first_turn
        .execute(
            "company.tool.search",
            &json!({"action": "load", "tools": ["company.project.update"]}),
        )
        .unwrap();
    assert!(loaded.contains("company.project.update"));
    drop(first_turn);

    // A new dispatcher (new user turn) reads the persisted loaded tool set.
    let permissions = CompanyPermissions::open(&db).unwrap();
    let access = PermissionAccess::for_employee(&permissions, "GH-0001").unwrap();
    let ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org,
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let second_turn = standard.dispatcher(CompanyProfile::Boss, access, ctx);
    let names: Vec<String> = second_turn
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(names.contains(&"company.project.update".to_owned()));
    assert!(second_turn.allows(
        "company.project.update",
        &json!({"project_id": "PRJ-0001", "priority": "urgent"})
    ));
    assert_eq!(
        second_turn.unavailable_reason("company.github.query"),
        Some(
            "TOOL_NOT_LOADED: company.github.query 是延迟加载工具，当前尚未加载；请先调用 company.tool.search action=\"load\" tools=[\"company.github.query\"]，或把 AI 工具模式切到完整工具".into()
        )
    );
}

#[test]
fn standard_mode_loads_deferred_tools_on_demand() {
    let (_registry, permissions, org) = setup();
    let boss = access(&permissions, "GH-0001");
    let standard = Arc::new(CompanyToolRegistry::with_mode(CompanyToolMode::Standard));
    let ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org,
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let dispatcher = standard.dispatcher(CompanyProfile::Boss, boss, ctx);
    let initial: Vec<_> = dispatcher
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(initial.contains(&"company.tool.search".to_owned()));
    assert!(!initial.contains(&"company.github.query".to_owned()));
    assert!(!dispatcher.allows(
        "company.github.query",
        &json!({"action": "search_repositories", "query": "graphite"})
    ));
    let search = dispatcher
        .execute(
            "company.tool.search",
            &json!({"action": "search", "query": "github"}),
        )
        .unwrap();
    assert!(search.contains("company.github.query"));
    let loaded = dispatcher
        .execute(
            "company.tool.search",
            &json!({"action": "load", "tools": ["company.github.query"]}),
        )
        .unwrap();
    assert!(loaded.contains("company.github.query"));
    let after: Vec<_> = dispatcher
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(after.contains(&"company.github.query".to_owned()));
    assert!(
        after.iter().position(|name| name == "company.tool.search")
            < after.iter().position(|name| name == "company.github.query")
    );
    assert!(dispatcher.allows(
        "company.github.query",
        &json!({"action": "search_repositories", "query": "graphite"})
    ));
    assert!(
        dispatcher
            .execute(
                "company.tool.search",
                &json!({"action": "load", "tools": ["company.task.query"]})
            )
            .is_err()
    );
}
