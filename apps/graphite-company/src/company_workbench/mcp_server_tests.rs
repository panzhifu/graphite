use super::*;

struct FakeHandler {
    tools: Vec<McpTool>,
}

impl McpHandler for FakeHandler {
    fn tools(&self) -> Vec<McpTool> {
        self.tools.clone()
    }

    fn call(&mut self, name: &str, arguments: &Value) -> Result<String, String> {
        if name == "echo" {
            Ok(arguments.to_string())
        } else {
            Err(format!("unknown tool {name}"))
        }
    }
}

fn handler() -> FakeHandler {
    FakeHandler {
        tools: vec![McpTool {
            name: "echo".into(),
            description: "Echo arguments".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } }
            }),
        }],
    }
}

#[test]
fn parses_server_arguments() {
    let parsed = McpServerArgs::parse([
        OsString::from("--config-root"),
        OsString::from("/tmp/graphite"),
        OsString::from("--employee"),
        OsString::from("GH-0007"),
        OsString::from("--session"),
        OsString::from("session-1"),
        OsString::from("--permission-mode"),
        OsString::from("readonly"),
    ])
    .unwrap();
    assert_eq!(parsed.config_root, PathBuf::from("/tmp/graphite"));
    assert_eq!(parsed.employee_id, "GH-0007");
    assert_eq!(parsed.session_id, "session-1");
    assert_eq!(parsed.permission_mode, "readonly");
    assert!(parsed.approval.is_none());
    assert!(parsed.task_id.is_none());
    assert!(parsed.activity_addr.is_none());
    assert!(parsed.session_events.is_none());
    let with_approval = McpServerArgs::parse([
        OsString::from("--config-root"),
        OsString::from("/tmp/graphite"),
        OsString::from("--employee"),
        OsString::from("GH-0007"),
        OsString::from("--session"),
        OsString::from("session-1"),
        OsString::from("--approval-addr"),
        OsString::from("127.0.0.1:9000"),
        OsString::from("--approval-token"),
        OsString::from("tok"),
    ])
    .unwrap();
    assert_eq!(
        with_approval.approval,
        Some(McpApprovalEndpoint {
            addr: "127.0.0.1:9000".into(),
            token: "tok".into()
        })
    );
    assert!(
        McpServerArgs::parse([
            OsString::from("--config-root"),
            OsString::from("/x"),
            OsString::from("--employee"),
            OsString::from("GH-1"),
            OsString::from("--session"),
            OsString::from("s"),
            OsString::from("--approval-addr"),
            OsString::from("127.0.0.1:1"),
        ])
        .is_err()
    );
    let with_events = McpServerArgs::parse([
        OsString::from("--config-root"),
        OsString::from("/tmp/graphite"),
        OsString::from("--employee"),
        OsString::from("GH-0007"),
        OsString::from("--session"),
        OsString::from("session-1"),
        OsString::from("--session-events"),
        OsString::from("/tmp/graphite/events.jsonl"),
    ])
    .unwrap();
    assert_eq!(
        with_events.session_events,
        Some(PathBuf::from("/tmp/graphite/events.jsonl"))
    );
    let with_task = McpServerArgs::parse([
        OsString::from("--config-root"),
        OsString::from("/tmp/graphite"),
        OsString::from("--employee"),
        OsString::from("GH-0007"),
        OsString::from("--session"),
        OsString::from("session-1"),
        OsString::from("--task-id"),
        OsString::from("task-123"),
        OsString::from("--activity-addr"),
        OsString::from("127.0.0.1:4567"),
    ])
    .unwrap();
    assert_eq!(with_task.task_id.as_deref(), Some("task-123"));
    assert_eq!(with_task.activity_addr.as_deref(), Some("127.0.0.1:4567"));
    assert_eq!(
        activity_task_id(Some("fallback"), &json!({"task_id": "arg-task"})),
        Some("arg-task")
    );
    assert_eq!(
        activity_task_id(Some("fallback"), &json!({})),
        Some("fallback")
    );
    assert_eq!(activity_task_id(None, &json!({"task_id": "  "})), None);
    assert!(McpServerArgs::parse([OsString::from("--employee")]).is_err());
    assert!(
        McpServerArgs::parse([
            OsString::from("--config-root"),
            OsString::from("/x"),
            OsString::from("--bogus"),
            OsString::from("1")
        ])
        .is_err()
    );
}

#[test]
fn handles_initialize_list_and_call_over_stdio() {
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\"}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"echo\",\"arguments\":{\"text\":\"hi\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"missing\",\"arguments\":{}}}\n"
    );
    let mut reader = std::io::BufReader::new(input.as_bytes());
    let mut output = Vec::new();
    let mut handler = handler();
    serve(&mut reader, &mut output, &mut handler).unwrap();
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(lines[0]["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(lines[1]["result"]["tools"][0]["name"], "echo");
    assert_eq!(
        lines[1]["result"]["tools"][0]["inputSchema"]["properties"]["text"]["type"],
        "string"
    );
    assert_eq!(lines[2]["result"]["isError"], false);
    assert!(
        lines[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("hi")
    );
    assert_eq!(lines[3]["result"]["isError"], true);
    assert!(
        lines[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown tool missing")
    );
}

#[test]
fn spooled_session_events_round_trip_and_remove_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let events = vec![
        pg_agent_core::SessionEvent::SandboxMode {
            mode: "read-only".into(),
        },
        pg_agent_core::SessionEvent::System {
            text: "from mcp".into(),
        },
    ];
    append_spooled_events(&path, &events);
    let mut session = pg_agent_core::Session::new(pg_agent_core::SessionId::generate());
    append_session_events(&path, &mut session);
    assert!(!path.exists());
    let stored: Vec<_> = session.events().cloned().collect();
    assert_eq!(stored, events);
}

#[test]
fn maps_claude_permission_tools_and_builds_responses() {
    let bash = json!({"command": "cargo test", "cwd": "/w"});
    let (tool, args) = map_claude_permission_tool("Bash", &bash);
    assert_eq!(tool, "developer.shell");
    assert_eq!(args["command"], "cargo test");
    assert_eq!(args["workspace"], "/w");
    let (tool, args) = map_claude_permission_tool("Edit", &bash);
    assert_eq!(tool, "claude.Edit");
    assert_eq!(args, bash);

    let request = json!({"tool_name": "Bash", "input": {"command": "ls"}, "tool_use_id": "tu-1"});
    let allow = claude_permission_response(true, &request);
    assert_eq!(allow["behavior"], "allow");
    assert_eq!(allow["updatedInput"]["command"], "ls");
    assert_eq!(allow["toolUseID"], "tu-1");
    let deny = claude_permission_response(false, &request);
    assert_eq!(deny["behavior"], "deny");
    assert!(deny.get("updatedInput").is_none());
}

#[test]
fn unknown_method_returns_jsonrpc_error() {
    let response = handle_message(
        &json!({"jsonrpc":"2.0","id":"x","method":"bogus"}),
        &mut handler(),
    )
    .unwrap();
    assert_eq!(response["id"], "x");
    assert_eq!(response["error"]["code"], -32601);
    assert!(
        handle_message(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            &mut handler()
        )
        .is_none()
    );
}

#[test]
fn permission_policy_matches_company_risk_rules() {
    let shell = json!({"workspace": "/w", "command": "cargo test"});
    let verdict = |mode: &str, risk, tool: &str, args: &Value, sandbox_first: bool| {
        permission_verdict(mode, risk, tool, args, sandbox_first)
    };
    assert_eq!(
        verdict(
            "trust",
            ToolRisk::ReadOnly,
            "company.task.query",
            &json!({}),
            false
        ),
        PermissionVerdict::Allow
    );
    assert_eq!(
        verdict(
            "trust",
            ToolRisk::Write,
            "company.task.create",
            &json!({}),
            false
        ),
        PermissionVerdict::Allow
    );
    assert!(matches!(
        verdict(
            "readonly",
            ToolRisk::Write,
            "company.task.create",
            &json!({}),
            false
        ),
        PermissionVerdict::Deny(_)
    ));
    assert!(matches!(
        verdict(
            "deny",
            ToolRisk::ReadOnly,
            "company.task.query",
            &json!({}),
            false
        ),
        PermissionVerdict::Deny(_)
    ));
    assert_eq!(
        verdict("trust", ToolRisk::Shell, "developer.shell", &shell, true),
        PermissionVerdict::Allow
    );
    assert_eq!(
        verdict("trust", ToolRisk::Shell, "developer.shell", &shell, false),
        PermissionVerdict::Ask
    );
    let dangerous = json!({"workspace": "/w", "command": "sudo rm file"});
    assert!(matches!(
        verdict(
            "trust",
            ToolRisk::Shell,
            "developer.shell",
            &dangerous,
            true
        ),
        PermissionVerdict::Deny(_)
    ));
    let network = json!({"query": "x"});
    assert_eq!(
        verdict(
            "trust",
            ToolRisk::Network,
            "company.github.write",
            &network,
            true
        ),
        PermissionVerdict::Ask
    );
    assert_eq!(
        verdict(
            "yolo",
            ToolRisk::Network,
            "company.github.write",
            &network,
            false
        ),
        PermissionVerdict::Allow
    );
    let worktree = json!({"action": "list"});
    assert_eq!(
        verdict(
            "trust",
            ToolRisk::Shell,
            "developer.worktree",
            &worktree,
            false
        ),
        PermissionVerdict::Allow
    );
}

#[test]
fn fallback_task_prefers_non_terminal_assigned_task() {
    use crate::company_workbench::model::EmployeeId;
    use crate::company_workbench::task::Task;

    let employee = || EmployeeId::new("GH-0007").unwrap();
    let unassigned = Task::new("未分派", None, None, Vec::new())
        .unwrap()
        .with_project(Some("PRJ-0001".into()));
    let mut cancelled = Task::new("已取消", None, Some(employee()), Vec::new())
        .unwrap()
        .with_project(Some("PRJ-0001".into()));
    cancelled.cancel("不再需要").unwrap();
    let mut ready = Task::new("待开始", None, Some(employee()), Vec::new())
        .unwrap()
        .with_project(Some("PRJ-0001".into()));
    ready.mark_ready().unwrap();
    let other = Task::new(
        "别人的任务",
        None,
        Some(EmployeeId::new("GH-0008").unwrap()),
        Vec::new(),
    )
    .unwrap()
    .with_project(Some("PRJ-0001".into()));
    let tasks = vec![unassigned, cancelled, ready.clone(), other];
    assert_eq!(
        fallback_task_id(&tasks, "GH-0007", None),
        Some(ready.id().to_string())
    );
    assert_eq!(
        fallback_task_id(&tasks, "GH-0009", None),
        Some(ready.id().to_string())
    );
    // 员工没有负责任务时优先回退到所在部门的非终态任务。
    let department_id = crate::company_workbench::model::DepartmentId::new("7").unwrap();
    let department_task = Task::new("部门任务", Some(department_id), None, Vec::new()).unwrap();
    assert_eq!(
        fallback_task_id(std::slice::from_ref(&department_task), "GH-0009", Some("7")),
        Some(department_task.id().to_string())
    );
    // 连部门任务都没有时回退到公司最近活跃的非终态任务。
    let mut done = ready.clone();
    done.cancel("done").unwrap();
    assert_eq!(
        fallback_task_id(std::slice::from_ref(&done), "GH-0007", None),
        Some(done.id().to_string())
    );
}

#[test]
fn create_fallback_task_creates_a_proposed_task_when_company_has_no_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let task_id = create_fallback_task(dir.path(), "GH-0007", None).expect("fallback task");
    let workspace = crate::company_workbench::workspace_store::CompanyWorkspace::new(dir.path());
    let repository =
        crate::company_workbench::canvas_task_repository::CanvasTaskRepository::open_in_workspace(
            &workspace,
        )
        .unwrap();
    let tasks = crate::company_workbench::ledger::TaskLedger::new(repository)
        .list()
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id().to_string(), task_id);
    assert_eq!(tasks[0].title(), "外部 Agent 会话 · GH-0007");
    assert_eq!(
        tasks[0].assignee_id().map(|id| id.as_str()),
        Some("GH-0007")
    );
}
