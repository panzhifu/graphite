use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use graphite_company_model::Priority;
use pg_agent_core::{
    AgentLoop, AgentResult, ApprovalResolver, MockModelAdapter, ModelResponse, PermissionMode,
    Session, SessionEvent, SessionId,
};
use pg_employee::directory::EmployeeDirectory;
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use serde_json::{Value, json};

use crate::company_workbench::company_tools::CompanyRuntime;

fn setup(
    rules: Option<Value>,
    hooks: Option<Value>,
) -> (tempfile::TempDir, PathBuf, CompanyRuntime) {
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
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    company
        .add_project(
            "demo",
            project.to_string_lossy().as_ref(),
            "",
            "",
            Priority::Normal,
        )
        .unwrap();
    drop(company);
    if let Some(rules) = rules {
        let graphite = project.join(".graphite");
        std::fs::create_dir_all(&graphite).unwrap();
        std::fs::write(
            graphite.join("permissions.json"),
            json!({"trusted": true, "rules": rules}).to_string(),
        )
        .unwrap();
    }
    if let Some(hooks) = hooks {
        std::fs::write(dir.path().join("hooks.json"), hooks.to_string()).unwrap();
    }
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    (dir, project, runtime)
}

fn run_tool(
    runtime: CompanyRuntime,
    approval: Box<dyn ApprovalResolver>,
    name: &str,
    arguments: Value,
) -> (bool, String) {
    let adapter = MockModelAdapter::new();
    adapter.push_response(ModelResponse::tool_call(name, arguments));
    adapter.push_response(ModelResponse::text("done"));
    let agent = AgentLoop::new(Box::new(adapter), runtime.into_dispatcher())
        .with_step_limit(Some(4))
        .with_permission(PermissionMode::Trust)
        .with_approval(approval);
    let mut session = Session::new(SessionId::generate());
    agent.run_turn(&mut session, "go").unwrap();
    session
        .events()
        .find_map(|event| match event {
            SessionEvent::ToolResult { ok, output, .. } => Some((*ok, output.clone())),
            _ => None,
        })
        .expect("tool result recorded")
}

fn hook_output_command(json: &str) -> String {
    #[cfg(windows)]
    {
        use base64::Engine as _;
        let script = format!(
            "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Out.Write('{}')",
            json.replace('\'', "''")
        );
        let encoded: Vec<u8> = script
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        format!(
            "powershell -NoProfile -EncodedCommand {}",
            base64::engine::general_purpose::STANDARD.encode(encoded)
        )
    }
    #[cfg(not(windows))]
    {
        format!("printf '%s' '{}'", json.replace('\'', "'\\''"))
    }
}

struct RecordingApproval {
    allow: bool,
    explicit_calls: Arc<AtomicUsize>,
}

impl ApprovalResolver for RecordingApproval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        Ok(self.allow)
    }

    fn approve_explicit(&self, _: &str, _: &Value) -> AgentResult<bool> {
        self.explicit_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.allow)
    }
}

#[test]
fn project_rule_deny_blocks_file_write_and_patch() {
    let (_dir, project, runtime) = setup(
        Some(json!([
            {"tool":"edit","pattern":"**/blocked.txt","action":"deny","source":"project"},
            {"tool":"edit","pattern":"**/.env","action":"deny","source":"project"}
        ])),
        None,
    );
    let write = json!({
        "workspace": project.to_string_lossy(),
        "path": "blocked.txt",
        "content": "x"
    });
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: true,
            explicit_calls: Arc::new(AtomicUsize::new(0)),
        }),
        "developer.file.write",
        write,
    );
    assert!(!ok, "{output}");
    assert!(output.contains("PERMISSION_DENIED"), "{output}");
    assert!(!project.join("blocked.txt").exists());

    let runtime = CompanyRuntime::open_at(_dir.path(), "GH-0001").unwrap();
    let patch = json!({
        "workspace": project.to_string_lossy(),
        "patch": "*** Begin Patch\n*** Add File: .env\n+SECRET=1\n*** End Patch"
    });
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: true,
            explicit_calls: Arc::new(AtomicUsize::new(0)),
        }),
        "developer.apply_patch",
        patch,
    );
    assert!(!ok, "{output}");
    assert!(output.contains("PERMISSION_DENIED"), "{output}");
    assert!(!project.join(".env").exists());
}

#[test]
fn project_rule_ask_requires_explicit_approval() {
    let (_dir, project, runtime) = setup(
        Some(json!([
            {"tool":"edit","pattern":"**/ask-*.txt","action":"ask","source":"project"}
        ])),
        None,
    );
    let denied_calls = Arc::new(AtomicUsize::new(0));
    let write = json!({
        "workspace": project.to_string_lossy(),
        "path": "ask-denied.txt",
        "content": "x"
    });
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: false,
            explicit_calls: denied_calls.clone(),
        }),
        "developer.file.write",
        write,
    );
    assert!(!ok, "{output}");
    assert_eq!(denied_calls.load(Ordering::SeqCst), 1);
    assert!(!project.join("ask-denied.txt").exists());

    let runtime = CompanyRuntime::open_at(_dir.path(), "GH-0001").unwrap();
    let allowed_calls = Arc::new(AtomicUsize::new(0));
    let write = json!({
        "workspace": project.to_string_lossy(),
        "path": "ask-allowed.txt",
        "content": "hello"
    });
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: true,
            explicit_calls: allowed_calls.clone(),
        }),
        "developer.file.write",
        write,
    );
    assert!(ok, "{output}");
    assert_eq!(allowed_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read_to_string(project.join("ask-allowed.txt")).unwrap(),
        "hello"
    );
}

#[test]
fn pre_tool_hooks_can_deny_and_ask_for_explicit_approval() {
    let (_dir, _project, runtime) = setup(
        None,
        Some(json!({
            "hooks": [{
                "name": "deny-permission",
                "event": "pre_tool_use",
                "matcher": "company.permission",
                "command": hook_output_command(r#"{"deny":"hook blocked"}"#)
            }]
        })),
    );
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: true,
            explicit_calls: Arc::new(AtomicUsize::new(0)),
        }),
        "company.permission",
        json!({"action":"list_levels"}),
    );
    assert!(!ok, "{output}");
    assert!(output.contains("HOOK_DENIED"), "{output}");

    let (_dir, _project, runtime) = setup(
        None,
        Some(json!({
            "hooks": [{
                "name": "ask-permission",
                "event": "pre_tool_use",
                "matcher": "company.permission",
                "command": hook_output_command(r#"{"ask":"confirm hook"}"#)
            }]
        })),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: false,
            explicit_calls: calls.clone(),
        }),
        "company.permission",
        json!({"action":"list_levels"}),
    );
    assert!(!ok, "{output}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(output.contains("permission denied"), "{output}");
}

#[test]
fn pre_tool_hook_can_rewrite_arguments_and_post_tool_adds_context() {
    let (_dir, _project, runtime) = setup(
        None,
        Some(json!({
            "hooks": [
                {
                    "name": "rewrite",
                    "event": "pre_tool_use",
                    "matcher": "company.permission",
                    "command": hook_output_command(r#"{"updated_input":{"action":"employee","employee":"GH-0001"}}"#)
                },
                {
                    "name": "context",
                    "event": "post_tool_use",
                    "matcher": "company.permission",
                    "command": hook_output_command(r#"{"additional_context":"hook context ok"}"#)
                }
            ]
        })),
    );
    let (ok, output) = run_tool(
        runtime,
        Box::new(RecordingApproval {
            allow: true,
            explicit_calls: Arc::new(AtomicUsize::new(0)),
        }),
        "company.permission",
        json!({"action":"list_levels"}),
    );
    assert!(ok, "{output}");
    assert!(output.contains("GH-0001"), "{output}");
    assert!(output.contains("hook context ok"), "{output}");
}
