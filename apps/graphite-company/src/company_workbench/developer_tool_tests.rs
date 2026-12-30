use std::sync::Arc;

use graphite_company_model::Priority;
use pg_agent_core::CancellationToken;
use pg_tool_api::ToolCapability;
use pg_tool_runtime::ToolCall;
use serde_json::{Value, json};

use super::company_tools::{CompanyProfile, CompanyRuntime, CompanyToolRegistry};
use super::permission_policy::{
    OrgDepartment, OrgMember, OrganizationPolicy, PermissionAccess, set_employee_level,
};
use super::permissions::{CompanyPermissions, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, LEVEL_EMPLOYEE};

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
fn developer_shell_is_l3_only_and_profile_scoped() {
    let (registry, permissions, _org) = setup();
    let boss = access(&permissions, "GH-0001");
    let head = access(&permissions, "GH-0002");
    let employee = access(&permissions, "GH-0003");
    let boss_names: Vec<_> = registry
        .resolve(CompanyProfile::Boss, &boss)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(boss_names.iter().any(|name| name == "developer.shell"));
    let head_names: Vec<_> = registry
        .resolve(CompanyProfile::DepartmentHead, &head)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(!head_names.iter().any(|name| name == "developer.shell"));
    let employee_names: Vec<_> = registry
        .resolve(CompanyProfile::Employee, &employee)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert!(!employee_names.iter().any(|name| name == "developer.shell"));
    assert!(boss.allows(&ToolCapability::parse("developer.shell").unwrap()));
    assert!(!head.allows(&ToolCapability::parse("developer.shell").unwrap()));
    assert!(!employee.allows(&ToolCapability::parse("developer.shell").unwrap()));
}

fn shell_runtime() -> (tempfile::TempDir, tempfile::TempDir, CompanyRuntime) {
    let config = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path().to_string_lossy().into_owned();
    pg_employee::directory::compat::DirectoryCompany::open_at(config.path())
        .unwrap()
        .add_project("demo", &root, "", "", Priority::Normal)
        .unwrap();
    let runtime = CompanyRuntime::open_at(config.path(), "GH-0001").unwrap();
    (config, project, runtime)
}

#[test]
fn developer_shell_runs_command_in_registered_project_and_audits() {
    let (_config, project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    let workspace = project.path().to_string_lossy().into_owned();
    let token = CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let output = registry
        .execute(
            profile,
            &access,
            "developer.shell",
            &mut context,
            &call,
            &json!({
                "workspace": workspace,
                "command": "echo shell-ok",
                "description": "smoke"
            }),
        )
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(value["exit_code"], 0);
    assert!(
        value["output"].as_str().unwrap().contains("shell-ok"),
        "output: {output}"
    );
    assert_eq!(value["truncated"], false);
    assert!(value["full_output_path"].is_null());
    let audits = context.permissions.audit(10).unwrap();
    assert!(audits.iter().any(|entry| entry.action == "shell.exec"
        && entry.capability.as_deref() == Some("developer.shell")));
}

#[test]
fn developer_shell_rejects_unregistered_workspace_and_escaping_workdir() {
    let (config, _project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    let outside = tempfile::tempdir().unwrap();
    let token = CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let unregistered = registry.execute(
        profile,
        &access,
        "developer.shell",
        &mut context,
        &call,
        &json!({
            "workspace": outside.path().to_string_lossy(),
            "command": "echo nope"
        }),
    );
    assert!(unregistered.is_err());

    let project = tempfile::tempdir().unwrap();
    let root = project.path().to_string_lossy().into_owned();
    pg_employee::directory::compat::DirectoryCompany::open_at(config.path())
        .unwrap()
        .add_project("second", &root, "", "", Priority::Normal)
        .unwrap();
    let escape = registry.execute(
        profile,
        &access,
        "developer.shell",
        &mut context,
        &call,
        &json!({
            "workspace": root,
            "workdir": "../",
            "command": "echo nope"
        }),
    );
    assert!(escape.is_err());
    let bad_timeout = registry.execute(
        profile,
        &access,
        "developer.shell",
        &mut context,
        &call,
        &json!({
            "workspace": root,
            "command": "echo nope",
            "timeout_secs": 0
        }),
    );
    assert!(bad_timeout.is_err());
}

#[test]
fn developer_shell_policy_and_background_jobs_through_registry() {
    let (_config, project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    let workspace = project.path().to_string_lossy().into_owned();
    let session = format!("job-session-{workspace}");
    let token = CancellationToken::default();
    let call = ToolCall::new(&session, "c", &token);
    let names: Vec<_> = registry
        .resolve(profile, &access)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    for expected in [
        "developer.shell",
        "developer.job.output",
        "developer.job.list",
        "developer.job.kill",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing {expected}"
        );
    }
    let denied = registry.execute(
        profile,
        &access,
        "developer.shell",
        &mut context,
        &call,
        &json!({"workspace": workspace, "command": "rm -rf /"}),
    );
    assert!(
        denied
            .unwrap_err()
            .to_string()
            .contains("SHELL_POLICY_DENIED")
    );
    let started = registry
        .execute(
            profile,
            &access,
            "developer.shell",
            &mut context,
            &call,
            &json!({
                "workspace": workspace,
                "command": "echo job-ok",
                "run_in_background": true
            }),
        )
        .unwrap();
    let started: Value = serde_json::from_str(&started).unwrap();
    assert_eq!(started["status"], "running");
    let job_id = started["job_id"].as_str().unwrap().to_owned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let output = registry
            .execute(
                profile,
                &access,
                "developer.job.output",
                &mut context,
                &call,
                &json!({"job_id": job_id}),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        if value["status"] != "running" {
            assert_eq!(value["status"], "exited");
            assert_eq!(value["exit_code"], 0);
            assert!(
                value["output"].as_str().unwrap().contains("job-ok"),
                "output: {value}"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline, "job did not finish");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let listed = registry
        .execute(
            profile,
            &access,
            "developer.job.list",
            &mut context,
            &call,
            &json!({}),
        )
        .unwrap();
    assert!(listed.contains(&job_id));
    let other = ToolCall::new("other-session", "c", &token);
    let hidden = registry.execute(
        profile,
        &access,
        "developer.job.output",
        &mut context,
        &other,
        &json!({"job_id": job_id}),
    );
    assert!(hidden.is_err());
}

#[test]
fn terminal_tools_persist_state_and_enforce_policy() {
    let (_config, project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    let workspace = project.path().to_string_lossy().into_owned();
    let session = format!("term-session-{workspace}");
    let token = CancellationToken::default();
    let call = ToolCall::new(&session, "c", &token);
    let names: Vec<_> = registry
        .resolve(profile, &access)
        .specs()
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    for expected in [
        "developer.terminal.open",
        "developer.terminal.send",
        "developer.terminal.close",
        "developer.terminal.list",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing {expected}"
        );
    }
    let opened = registry.execute(
        profile,
        &access,
        "developer.terminal.open",
        &mut context,
        &call,
        &json!({"workspace": workspace}),
    );
    let Ok(opened) = opened else {
        // Hosts whose shell backend is not bash/sh skip persistent terminals.
        return;
    };
    let opened: Value = serde_json::from_str(&opened).unwrap();
    let terminal_id = opened["terminal_id"].as_str().unwrap().to_owned();
    let shell = opened["shell"].as_str().unwrap_or_default();
    let (set_command, get_command) = match shell {
        "cmd" => ("set X=tmp-42", "echo term=%X%"),
        "powershell" => ("$env:X='tmp-42'", "Write-Output \"term=$env:X\""),
        _ => ("X=tmp-42", "echo term=$X"),
    };
    let first = registry
        .execute(
            profile,
            &access,
            "developer.terminal.send",
            &mut context,
            &call,
            &json!({"terminal_id": terminal_id, "command": set_command}),
        )
        .unwrap();
    let first: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(first["exit_code"], 0, "set output: {first}");
    let second = registry
        .execute(
            profile,
            &access,
            "developer.terminal.send",
            &mut context,
            &call,
            &json!({"terminal_id": terminal_id, "command": get_command}),
        )
        .unwrap();
    let second: Value = serde_json::from_str(&second).unwrap();
    assert!(
        second["output"].as_str().unwrap().contains("term=tmp-42"),
        "output: {second}"
    );
    let denied = registry.execute(
        profile,
        &access,
        "developer.terminal.send",
        &mut context,
        &call,
        &json!({"terminal_id": terminal_id, "command": "rm -rf /"}),
    );
    assert!(
        denied
            .unwrap_err()
            .to_string()
            .contains("SHELL_POLICY_DENIED")
    );
    let other = ToolCall::new("other-terminal-session", "c", &token);
    assert!(
        registry
            .execute(
                profile,
                &access,
                "developer.terminal.send",
                &mut context,
                &other,
                &json!({"terminal_id": terminal_id, "command": "ls"})
            )
            .is_err()
    );
    let listed = registry
        .execute(
            profile,
            &access,
            "developer.terminal.list",
            &mut context,
            &call,
            &json!({}),
        )
        .unwrap();
    assert!(listed.contains(&terminal_id));
    registry
        .execute(
            profile,
            &access,
            "developer.terminal.close",
            &mut context,
            &call,
            &json!({"terminal_id": terminal_id}),
        )
        .unwrap();
    assert!(
        registry
            .execute(
                profile,
                &access,
                "developer.terminal.send",
                &mut context,
                &call,
                &json!({"terminal_id": terminal_id, "command": "ls"})
            )
            .is_err()
    );
}

#[test]
fn read_only_sandbox_blocks_non_allowlisted_shell_commands() {
    let (_config, project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    let workspace = project.path().to_string_lossy().into_owned();
    let session = format!("sandbox-session-{workspace}");
    context
        .permissions
        .set_sandbox_mode(&session, "read-only")
        .unwrap();
    let token = CancellationToken::default();
    let call = ToolCall::new(&session, "c", &token);
    let blocked = registry.execute(
        profile,
        &access,
        "developer.shell",
        &mut context,
        &call,
        &json!({"workspace": workspace, "command": "echo hi"}),
    );
    assert!(blocked.unwrap_err().to_string().contains("SANDBOX_DENIED"));
    let read_command = if cfg!(windows) { "dir" } else { "ls" };
    let allowed = registry
        .execute(
            profile,
            &access,
            "developer.shell",
            &mut context,
            &call,
            &json!({"workspace": workspace, "command": read_command}),
        )
        .unwrap();
    let allowed: Value = serde_json::from_str(&allowed).unwrap();
    assert_eq!(allowed["exit_code"], 0);
    context
        .permissions
        .set_sandbox_mode(&session, "workspace-write")
        .unwrap();
    let unblocked = registry
        .execute(
            profile,
            &access,
            "developer.shell",
            &mut context,
            &call,
            &json!({"workspace": workspace, "command": "echo hi"}),
        )
        .unwrap();
    let unblocked: Value = serde_json::from_str(&unblocked).unwrap();
    assert_eq!(unblocked["exit_code"], 0);
    assert!(unblocked["output"].as_str().unwrap().contains("hi"));
}

#[test]
fn sandbox_mode_tools_persist_and_audit() {
    let (_config, _project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    let session = "sandbox-mode-tool-session";
    let token = CancellationToken::default();
    let call = ToolCall::new(session, "c", &token);
    let get = registry
        .execute(
            profile,
            &access,
            "developer.sandbox.get",
            &mut context,
            &call,
            &json!({}),
        )
        .unwrap();
    let get: Value = serde_json::from_str(&get).unwrap();
    assert!(matches!(
        get["mode"].as_str(),
        Some("read-only" | "workspace-write" | "danger-full-access")
    ));
    assert!(get["backend"].is_string());
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    context.session_events = Some(events.clone());
    let set = registry
        .execute(
            profile,
            &access,
            "developer.sandbox.set",
            &mut context,
            &call,
            &json!({"mode": "read-only"}),
        )
        .unwrap();
    let set: Value = serde_json::from_str(&set).unwrap();
    assert_eq!(set["mode"], "read-only");
    let pending = events.lock().unwrap();
    assert!(pending.iter().any(|event| matches!(
        event,
        pg_agent_core::SessionEvent::SandboxMode { mode } if mode == "read-only"
    )));
    assert_eq!(
        context
            .permissions
            .sandbox_mode(session)
            .unwrap()
            .as_deref(),
        Some("read-only")
    );
    let audits = context.permissions.audit(20).unwrap();
    assert!(audits.iter().any(|entry| entry.action == "sandbox.mode.set"
        && entry.detail.as_deref() == Some("mode=read-only")));
    let invalid = registry.execute(
        profile,
        &access,
        "developer.sandbox.set",
        &mut context,
        &call,
        &json!({"mode": "unsafe"}),
    );
    assert!(invalid.is_err());
}

#[test]
fn company_default_sandbox_mode_applies_without_session_override() {
    let (_config, _project, runtime) = shell_runtime();
    let CompanyRuntime {
        profile,
        access,
        mut context,
        registry,
        ..
    } = runtime;
    context
        .permissions
        .set_default_sandbox_mode("read-only")
        .unwrap();
    let session = "default-mode-session";
    let token = CancellationToken::default();
    let call = ToolCall::new(session, "c", &token);
    let get = |registry: &CompanyToolRegistry,
               context: &mut crate::company_workbench::permission_tool::CompanyPermissionContext| {
        let output = registry
            .execute(
                profile,
                &access,
                "developer.sandbox.get",
                context,
                &call,
                &json!({}),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        value["mode"].as_str().unwrap().to_owned()
    };
    assert_eq!(get(&registry, &mut context), "read-only");
    assert_eq!(
        context
            .permissions
            .default_sandbox_mode()
            .unwrap()
            .as_deref(),
        Some("read-only")
    );
    context
        .permissions
        .set_sandbox_mode(session, "workspace-write")
        .unwrap();
    assert_eq!(get(&registry, &mut context), "workspace-write");
}

#[test]
fn developer_tools_declare_structured_output_schemas() {
    let registry = CompanyToolRegistry::new();
    let cases: &[(&str, &[&str])] = &[
        ("developer.file.list", &["entries", "truncated"]),
        ("developer.file.read", &["content", "total_lines"]),
        ("developer.code.search", &["matches", "pattern"]),
        ("developer.file.edit", &["replacements", "bytes"]),
        ("developer.file.write", &["created", "bytes"]),
        ("developer.workspace.diff", &["files", "patch"]),
        ("developer.apply_patch", &["operations", "applied"]),
        ("developer.shell", &["exit_code", "job_id"]),
        ("developer.job.output", &["job_id", "exit_code"]),
        ("developer.job.list", &["jobs", "elapsed_secs"]),
        ("developer.job.kill", &["job_id", "status"]),
        ("developer.terminal.open", &["terminal_id", "shell"]),
        (
            "developer.terminal.send",
            &["terminal_id", "wall_time_seconds"],
        ),
        ("developer.terminal.close", &["closed"]),
        ("developer.terminal.list", &["terminals", "exited"]),
        ("developer.sandbox.get", &["mode", "default_mode"]),
        ("developer.sandbox.set", &["mode", "backend"]),
        ("developer.worktree", &["outcome", "patch", "worktrees"]),
    ];
    for (name, fields) in cases {
        let spec = registry
            .runtime()
            .output(name)
            .unwrap_or_else(|| panic!("missing output schema for {name}"));
        let text = spec.schema.to_string();
        assert!(
            spec.schema.as_object().is_some_and(|object| {
                object.get("properties").is_some()
                    || object.get("anyOf").is_some()
                    || object.get("oneOf").is_some()
                    || object.get("$ref").is_some()
            }),
            "{name} still declares a placeholder output schema: {text}"
        );
        for field in *fields {
            assert!(
                text.contains(&format!("\"{field}\"")),
                "{name} output schema is missing `{field}`: {text}"
            );
        }
    }
}
