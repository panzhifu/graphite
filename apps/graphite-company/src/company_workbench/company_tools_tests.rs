use super::*;
use crate::company_workbench::permission_policy::{
    OrgDepartment, OrgMember, OrganizationPolicy, set_employee_level,
};
use crate::company_workbench::permissions::{
    CompanyPermissions, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE,
};
use pg_agent_core::{CancellationToken, ToolDispatcher};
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
        .resolve(CompanyProfile::Boss, &boss)
        .specs()
        .iter()
        .map(|s| s.name.clone())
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
        .resolve(CompanyProfile::DepartmentHead, &head)
        .specs()
        .iter()
        .map(|s| s.name.clone())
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
        .resolve(CompanyProfile::Employee, &employee)
        .specs()
        .iter()
        .map(|s| s.name.clone())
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
            .resolve(CompanyProfile::Employee, &elevated)
            .specs()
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
fn permitted_tools_are_direct_or_deferred_without_hidden_modes() {
    let (_registry, permissions, _org) = setup();
    let boss = access(&permissions, "GH-0001");
    let registry = CompanyToolRegistry::new();
    let discovered: Vec<String> = registry
        .discover(CompanyProfile::Boss, &boss)
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(discovered.iter().any(|name| name == "developer.shell"));
    assert!(
        discovered
            .iter()
            .any(|name| name == "company.project.query")
    );
    assert!(discovered.iter().any(|name| name == "company.task.query"));
    assert!(discovered.iter().any(|name| name == "company.permission"));
    assert!(discovered.iter().any(|name| name == "company.skill.load"));
    assert!(discovered.iter().any(|name| name == "tool_search"));
    for deferred in [
        "company.github.query",
        "company.memory.query",
        "company.project.register",
        "company.avatar.spec",
        "company.member.query",
        "company.message.send",
        "developer.terminal.open",
        "company.memory.review",
    ] {
        assert!(
            !discovered.iter().any(|name| name == deferred),
            "{deferred} should be deferred, not sent directly"
        );
    }

    let resolved: Vec<ToolSpec> = registry
        .resolve(CompanyProfile::Boss, &boss)
        .specs()
        .to_vec();
    let names: Vec<&str> = resolved.iter().map(|spec| spec.name.as_str()).collect();
    for name in [
        "company.member.query",
        "developer.terminal.open",
        "company.memory.review",
        "company.github.query",
        "company.avatar.spec",
        "company.project.register",
    ] {
        assert!(
            names.contains(&name),
            "{name} must be permitted, not hidden"
        );
    }
    assert!(resolved.iter().all(|spec| {
        spec.exposure() == pg_tool_api::ToolExposure::Direct
            || spec.exposure() == pg_tool_api::ToolExposure::Deferred
    }));
}

#[test]
fn loaded_deferred_tools_are_session_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("agent_company.db");
    let mut permissions = CompanyPermissions::open(&db).unwrap();
    let org = org();
    set_employee_level(&mut permissions, &org, "operator", "GH-0001", LEVEL_BOSS).unwrap();
    let access = PermissionAccess::for_employee(&permissions, "GH-0001").unwrap();
    let registry = Arc::new(CompanyToolRegistry::new());
    let ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org: org.clone(),
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let first_turn = registry.dispatcher(CompanyProfile::Boss, access.clone(), ctx);
    let loaded = first_turn
        .execute("tool_search", &json!({"query": "company.project.update"}))
        .unwrap();
    assert!(loaded.contains("company.project.update"));
    let pending = first_turn.drain_loaded_tools();
    assert!(pending.contains(&"company.project.update".to_owned()));
    drop(first_turn);

    let permissions = CompanyPermissions::open(&db).unwrap();
    let access = PermissionAccess::for_employee(&permissions, "GH-0001").unwrap();
    let ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org: org.clone(),
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let fresh_turn = registry.dispatcher(CompanyProfile::Boss, access.clone(), ctx);
    let names: Vec<String> = fresh_turn
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(!names.contains(&"company.project.update".to_owned()));
    assert!(
        fresh_turn
            .unavailable_reason("company.project.update")
            .is_some()
    );

    let permissions = CompanyPermissions::open(&db).unwrap();
    let resumed = registry.dispatcher_with_loaded(
        CompanyProfile::Boss,
        access,
        CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions,
            org,
            workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
            message_depth: 0,
            session_events: None,
        },
        pending,
    );
    assert!(
        resumed
            .specs()
            .iter()
            .any(|spec| spec.name == "company.project.update")
    );
    assert!(resumed.allows(
        "company.project.update",
        &json!({"project_id": "PRJ-0001", "priority": "urgent"})
    ));
}

#[test]
fn tool_search_activates_deferred_tools_in_one_call() {
    let (_registry, permissions, org) = setup();
    let boss = access(&permissions, "GH-0001");
    let registry = Arc::new(CompanyToolRegistry::new());
    let ctx = CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org,
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let dispatcher = registry.dispatcher(CompanyProfile::Boss, boss, ctx);
    let initial: Vec<_> = dispatcher
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(initial.contains(&"tool_search".to_owned()));
    assert!(!initial.contains(&"company.github.query".to_owned()));
    assert!(!dispatcher.allows(
        "company.github.query",
        &json!({"action": "search_repositories", "query": "graphite"})
    ));
    let search = dispatcher
        .execute("tool_search", &json!({"query": "github"}))
        .unwrap();
    assert!(search.contains("company.github.query"));
    let after: Vec<_> = dispatcher
        .specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert!(after.contains(&"company.github.query".to_owned()));
    assert!(
        after.iter().position(|name| name == "tool_search")
            < after.iter().position(|name| name == "company.github.query")
    );
    assert!(dispatcher.allows(
        "company.github.query",
        &json!({"action": "search_repositories", "query": "graphite"})
    ));
    // The old two-step protocol is intentionally gone.
    assert!(
        dispatcher
            .execute(
                "tool_search",
                &json!({"action": "load", "tools": ["company.task.query"]})
            )
            .is_err()
    );
}

#[test]
fn tool_search_finds_avatar_and_former_hidden_tools_by_name_or_alias() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let dispatcher = || {
        registry.dispatcher(
            CompanyProfile::Boss,
            PermissionAccess::operator(),
            CompanyPermissionContext {
                actor: "GH-0001".into(),
                permissions: CompanyPermissions::in_memory().unwrap(),
                org: OrganizationPolicy::new(),
                workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
                message_depth: 0,
                session_events: None,
            },
        )
    };
    for query in ["形象", "avatar", "avatar image"] {
        let search = dispatcher()
            .execute("tool_search", &json!({"query": query}))
            .unwrap();
        assert!(
            search.contains("company.avatar.spec") && search.contains("company.avatar.save"),
            "query {query} did not find avatar tools: {search}"
        );
    }
    let exact = dispatcher()
        .execute("tool_search", &json!({"query": "company.avatar.spec"}))
        .unwrap();
    assert!(exact.contains("company.avatar.spec"), "{exact}");
    let search = dispatcher()
        .execute("tool_search", &json!({"query": "成员"}))
        .unwrap();
    assert!(search.contains("company.member.query"), "{search}");
    let search = dispatcher()
        .execute("tool_search", &json!({"query": "终端"}))
        .unwrap();
    assert!(search.contains("developer.terminal.open"), "{search}");
}

#[test]
fn tool_search_validates_limit_and_reports_already_loaded() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let context = || CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions: CompanyPermissions::in_memory().unwrap(),
        org: OrganizationPolicy::new(),
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    };
    let dispatcher = registry.dispatcher(
        CompanyProfile::Boss,
        PermissionAccess::operator(),
        context(),
    );
    for limit in [0_u32, 21_u32] {
        let error = dispatcher
            .execute("tool_search", &json!({"query": "github", "limit": limit}))
            .unwrap_err();
        assert!(error.to_string().contains("limit must be between 1 and 20"));
    }

    let first = dispatcher
        .execute(
            "tool_search",
            &json!({"query": "company.project.update", "limit": 1}),
        )
        .unwrap();
    let first: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(first["loaded"], json!(["company.project.update"]));
    assert_eq!(first["already_loaded"], json!([]));
    let tool = &first["tools"][0];
    assert_eq!(tool["name"], "company.project.update");
    assert_eq!(tool["category"], "project");
    assert!(tool["required"].is_array());
    assert!(tool["guidance"].as_str().is_some());
    assert_eq!(
        dispatcher.drain_loaded_tools(),
        vec!["company.project.update".to_owned()]
    );

    let second = dispatcher
        .execute(
            "tool_search",
            &json!({"query": "company.project.update", "limit": 1}),
        )
        .unwrap();
    let second: Value = serde_json::from_str(&second).unwrap();
    assert_eq!(second["loaded"], json!([]));
    assert_eq!(second["already_loaded"], json!(["company.project.update"]));
    assert!(second["tools"].as_array().is_some_and(Vec::is_empty));
    assert!(dispatcher.drain_loaded_tools().is_empty());
}
