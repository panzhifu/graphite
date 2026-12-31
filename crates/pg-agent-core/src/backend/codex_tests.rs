use super::super::BackendMcpServer;
use super::*;
use std::sync::Arc;

fn settings() -> AgentBackendSettings {
    AgentBackendSettings::new(AgentBackendKind::Codex)
}

#[test]
fn builds_app_server_mcp_config_overrides() {
    let request = BackendTurnRequest::new("/work", "hello").with_mcp_servers(vec![
        BackendMcpServer::new(
            "graphite",
            "/opt/graphite-company",
            vec!["company-mcp".into(), "--employee".into(), "GH-0001".into()],
        )
        .with_env(vec![("MCP_TOKEN".into(), "abc".into())]),
    ]);
    let args = build_app_server_args(&settings(), &request);
    assert_eq!(args[0], "app-server");
    assert!(args.contains(&"mcp_servers.graphite.command=\"/opt/graphite-company\"".to_owned()));
    assert!(args.contains(
        &"mcp_servers.graphite.args=[\"company-mcp\", \"--employee\", \"GH-0001\"]".to_owned()
    ));
    assert!(args.contains(&"mcp_servers.graphite.env.MCP_TOKEN=\"abc\"".to_owned()));
}

#[test]
fn thread_params_carry_sandbox_model_and_instructions() {
    let request = BackendTurnRequest::new("/work", "hello")
        .with_permission_mode("readonly")
        .with_system_prompt(Some("be brief".into()));
    let params = thread_params(
        &settings().with_model(Some("gpt-5".into())),
        &request,
        "/work",
        None,
    );
    assert_eq!(params["cwd"], "/work");
    assert_eq!(params["approvalPolicy"], "on-request");
    assert_eq!(params["sandbox"], "read-only");
    assert_eq!(params["model"], "gpt-5");
    assert_eq!(params["developerInstructions"], "be brief");
    assert!(params.get("threadId").is_none());

    let resumed = thread_params(&settings(), &request, "/work", Some("thread-9"));
    assert_eq!(resumed["threadId"], "thread-9");
}

#[test]
fn parses_tool_items_and_usage() {
    let item = serde_json::json!({
        "id": "cmd-1",
        "type": "commandExecution",
        "command": "ls",
        "aggregatedOutput": "files",
        "exitCode": 0,
        "status": "completed"
    });
    let (id, name, args) = codex_tool_call_from_item(&item).unwrap();
    assert_eq!(id, "cmd-1");
    assert_eq!(name, "command_execution");
    assert_eq!(args["command"], "ls");
    let (ok, output) = codex_tool_result(&item);
    assert!(ok);
    assert_eq!(output, "files");
    let failed = serde_json::json!({
        "id": "cmd-2",
        "type": "commandExecution",
        "command": "false",
        "aggregatedOutput": "boom",
        "exitCode": 1,
        "status": "completed"
    });
    assert!(!codex_tool_result(&failed).0);

    let usage = parse_codex_usage(&serde_json::json!({
        "inputTokens": 11,
        "outputTokens": 5,
        "cachedInputTokens": 3,
        "cacheWriteInputTokens": 2
    }));
    assert_eq!(usage.input_tokens, 11);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.cache_read_tokens, 3);
    assert_eq!(usage.cache_write_tokens, 2);
}

#[test]
fn round_trips_with_fake_codex_app_server() {
    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake_codex_app_server.py");
    std::fs::write(
        &script,
        r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"userAgent": "fake", "codexHome": "/tmp", "platformFamily": "unix", "platformOs": "linux"}})
    elif method == "initialized":
        pass
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "thread-1"}}})
    elif method == "thread/resume":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": msg.get("params", {}).get("threadId", "thread-1")}}})
    elif method == "turn/start":
        input_blocks = msg.get("params", {}).get("input", [])
        assert any(block.get("type") == "localImage" for block in input_blocks), "missing localImage"
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": "turn-1", "status": "inProgress", "items": []}}})
        send({"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {"delta": "hello ", "itemId": "msg-1", "threadId": "thread-1", "turnId": "turn-1"}})
        send({"jsonrpc": "2.0", "method": "item/started", "params": {"item": {"id": "cmd-1", "type": "commandExecution", "command": "ls", "cwd": "."}, "threadId": "thread-1", "turnId": "turn-1", "startedAtMs": 1}})
        send({"jsonrpc": "2.0", "id": "approval-1", "method": "item/commandExecution/requestApproval", "params": {"threadId": "thread-1", "turnId": "turn-1", "itemId": "cmd-1", "command": "ls", "cwd": "."}})
    elif mid == "approval-1":
        decision = msg.get("result", {}).get("decision")
        if decision != "accept":
            send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-1", "turn": {"id": "turn-1", "status": "failed", "items": [], "error": {"message": "approval " + str(decision)}}}})
        else:
            send({"jsonrpc": "2.0", "method": "item/completed", "params": {"item": {"id": "cmd-1", "type": "commandExecution", "command": "ls", "aggregatedOutput": "files", "exitCode": 0, "status": "completed"}, "threadId": "thread-1", "turnId": "turn-1", "completedAtMs": 2}})
    elif method == "turn/steer":
        blocks = msg.get("params", {}).get("input", [])
        text = "".join(block.get("text", "") for block in blocks if block.get("type") == "text")
        assert "interjection" in text, text
        send({"jsonrpc": "2.0", "id": mid, "result": {"turnId": "turn-1"}})
        send({"jsonrpc": "2.0", "method": "thread/tokenUsage/updated", "params": {"threadId": "thread-1", "turnId": "turn-1", "tokenUsage": {"last": {"inputTokens": 11, "cachedInputTokens": 3, "outputTokens": 5, "reasoningOutputTokens": 0, "totalTokens": 16}}}})
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-1", "turn": {"id": "turn-1", "status": "completed", "items": []}}})
        sys.exit(0)
"#,
    )
    .unwrap();
    let command = process::fake_cli(dir.path(), &python, &script);
    let backend_settings = settings().with_command(command);
    let interjections = crate::InterjectionBuffer::new();
    let pusher = interjections.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        pusher.push(crate::Interjection::text("interjection note"));
    });
    let request = BackendTurnRequest::new(dir.path(), "hello")
        .with_permission_mode("trust")
        .with_images(vec![crate::ModelImage::new("image/png", "aGVsbG8=")])
        .with_interjections(interjections)
        .with_approval(Some(Arc::new(crate::AllowAllApproval)));
    let mut session = crate::Session::new(crate::SessionId::generate());
    let mut events = Vec::new();
    let outcome = crate::run_external_turn(
        &backend_settings,
        &request,
        &mut session,
        &crate::CancellationToken::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(outcome, TurnEndReason::Completed);
    assert_eq!(session.latest_backend_session("codex"), Some("thread-1"));
    assert!(session.events().any(|event| matches!(
        event,
        crate::SessionEvent::Assistant { text } if text == "hello "
    )));
    assert!(session.events().any(|event| matches!(
        event,
        crate::SessionEvent::ToolCall { name, .. } if name == "command_execution"
    )));
    assert!(session.events().any(|event| matches!(
        event,
        crate::SessionEvent::ToolResult { ok: true, output, .. } if output == "files"
    )));
    assert!(session.events().any(|event| matches!(
        event,
        crate::SessionEvent::Usage {
            input_tokens: 11,
            output_tokens: 5,
            cache_read_tokens: 3,
            ..
        }
    )));
}

#[test]
fn declines_command_approval_when_permission_mode_is_readonly() {
    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake_codex_readonly.py");
    std::fs::write(
        &script,
        r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"userAgent": "fake"}})
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "thread-ro"}}})
    elif method == "turn/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": "turn-1"}}})
        send({"jsonrpc": "2.0", "id": 99, "method": "item/commandExecution/requestApproval", "params": {"command": "rm file", "cwd": "."}})
    elif mid == 99:
        decision = msg.get("result", {}).get("decision")
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-ro", "turn": {"id": "turn-1", "status": "failed", "items": [], "error": {"message": "decision=" + str(decision)}}}})
        sys.exit(0)
"#,
    )
    .unwrap();
    let command = process::fake_cli(dir.path(), &python, &script);
    let backend_settings = settings().with_command(command);
    let request = BackendTurnRequest::new(dir.path(), "hello").with_permission_mode("readonly");
    let mut session = crate::Session::new(crate::SessionId::generate());
    let error = crate::run_external_turn(
        &backend_settings,
        &request,
        &mut session,
        &crate::CancellationToken::default(),
        &mut |_| Ok(()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("decision=decline"));
}

#[test]
fn cancels_a_running_codex_turn() {
    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hang_codex_app_server.py");
    std::fs::write(
        &script,
        r#"
import json, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"userAgent": "fake"}})
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "thread-hang"}}})
    elif method == "turn/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": "turn-1"}}})
        time.sleep(30)
"#,
    )
    .unwrap();
    let command = process::fake_cli(dir.path(), &python, &script);
    let backend_settings = settings().with_command(command);
    let cancel = crate::CancellationToken::default();
    let worker = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        worker.cancel();
    });
    let request = BackendTurnRequest::new(dir.path(), "hello");
    let mut session = crate::Session::new(crate::SessionId::generate());
    let error = crate::run_external_turn(
        &backend_settings,
        &request,
        &mut session,
        &cancel,
        &mut |_| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(error, AgentError::Cancelled));
}

#[test]
fn handles_legacy_and_non_approval_server_requests() {
    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake_codex_server_requests.py");
    std::fs::write(
        &script,
        r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

responses = {}
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"userAgent": "fake"}})
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "thread-req"}}})
    elif method == "turn/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": "turn-1"}}})
        send({"jsonrpc": "2.0", "id": 10, "method": "execCommandApproval", "params": {"callId": "c1", "conversationId": "thread-req", "command": ["echo", "hi"], "cwd": ".", "parsedCmd": []}})
        send({"jsonrpc": "2.0", "id": 11, "method": "applyPatchApproval", "params": {"callId": "c2", "conversationId": "thread-req", "fileChanges": {}}})
        send({"jsonrpc": "2.0", "id": 12, "method": "mcpServer/elicitation/request", "params": {"serverName": "srv", "threadId": "thread-req", "message": "need input", "mode": "form", "requestedSchema": {}}})
        send({"jsonrpc": "2.0", "id": 13, "method": "item/tool/requestUserInput", "params": {"isBlocking": True, "itemId": "i1", "questions": [], "threadId": "thread-req", "turnId": "turn-1"}})
        send({"jsonrpc": "2.0", "id": 14, "method": "item/tool/call", "params": {"arguments": {}, "callId": "c3", "threadId": "thread-req", "turnId": "turn-1", "tool": "dyn"}})
    elif method is None and mid in (10, 11, 12, 13, 14):
        responses[str(mid)] = msg.get("result", msg.get("error"))
        if len(responses) == 5:
            ok = (
                responses["10"].get("decision") == "approved"
                and responses["11"].get("decision") == "approved"
                and responses["12"].get("action") == "accept"
                and responses["12"].get("content") == {}
                and responses["13"].get("answers") == {}
                and "dynamic" in str(responses["14"].get("errorMessage", ""))
            )
            if ok:
                send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-req", "turn": {"id": "turn-1", "status": "completed", "items": []}}})
            else:
                send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-req", "turn": {"id": "turn-1", "status": "failed", "items": [], "error": {"message": "unexpected responses " + json.dumps(responses)}}}})
            sys.exit(0)
"#,
    )
    .unwrap();
    let command = process::fake_cli(dir.path(), &python, &script);
    let backend_settings = settings().with_command(command);
    let request = BackendTurnRequest::new(dir.path(), "hello")
        .with_permission_mode("trust")
        .with_approval(Some(Arc::new(crate::AllowAllApproval)));
    let mut session = crate::Session::new(crate::SessionId::generate());
    let outcome = crate::run_external_turn(
        &backend_settings,
        &request,
        &mut session,
        &crate::CancellationToken::default(),
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(outcome, TurnEndReason::Completed);
}

#[test]
fn collects_structured_form_answers_from_interaction() {
    use crate::{BackendFormOrigin, BackendFormRequest, BackendFormResponse, BackendInteraction};
    use std::sync::Mutex;

    struct FakeInteraction {
        requests: Mutex<Vec<BackendFormRequest>>,
    }

    impl BackendInteraction for FakeInteraction {
        fn request_form(
            &self,
            request: BackendFormRequest,
        ) -> crate::AgentResult<Option<BackendFormResponse>> {
            self.requests
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(request.clone());
            let mut values = std::collections::BTreeMap::new();
            match &request.origin {
                BackendFormOrigin::Elicitation { server, mode } if mode == "form" => {
                    assert_eq!(server, "srv");
                    values.insert("color".into(), "red".into());
                    values.insert("verbose".into(), "true".into());
                    values.insert("count".into(), "3".into());
                    values.insert("tags".into(), "a,b".into());
                    values.insert("level".into(), "high".into());
                }
                BackendFormOrigin::Elicitation { server, mode } => {
                    assert_eq!(server, "srv");
                    assert_eq!(mode, "url");
                    assert_eq!(request.url.as_deref(), Some("https://example.com/oauth"));
                }
                BackendFormOrigin::UserInput => {
                    values.insert("q1".into(), "hello".into());
                }
            }
            Ok(Some(BackendFormResponse { values }))
        }
    }

    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake_codex_forms.py");
    std::fs::write(
        &script,
        r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

responses = {}
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"userAgent": "fake"}})
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "thread-form"}}})
    elif method == "turn/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": "turn-1"}}})
        send({"jsonrpc": "2.0", "id": 20, "method": "mcpServer/elicitation/request", "params": {"serverName": "srv", "threadId": "thread-form", "message": "Pick options", "mode": "form", "requestedSchema": {"type": "object", "properties": {"color": {"type": "string", "enum": ["red", "blue"], "title": "Color"}, "verbose": {"type": "boolean", "title": "Verbose"}, "count": {"type": "number", "title": "Count"}, "tags": {"type": "array", "items": {"type": "string"}, "title": "Tags"}, "level": {"type": "string", "title": "Level", "default": "high"}}, "required": ["color"]}}})
        send({"jsonrpc": "2.0", "id": 21, "method": "item/tool/requestUserInput", "params": {"isBlocking": True, "itemId": "i1", "threadId": "thread-form", "turnId": "turn-1", "questions": [{"id": "q1", "header": "Name", "question": "Your name?", "options": [{"label": "Alice", "description": "first"}]}]}})
        send({"jsonrpc": "2.0", "id": 22, "method": "mcpServer/elicitation/request", "params": {"serverName": "srv", "threadId": "thread-form", "message": "Open link", "mode": "url", "url": "https://example.com/oauth"}})
    elif method is None and mid in (20, 21, 22):
        responses[str(mid)] = msg.get("result", msg.get("error"))
        if len(responses) == 3:
            elicitation = responses["20"]
            user_input = responses["21"]
            url_elicitation = responses["22"]
            ok = (
                elicitation.get("action") == "accept"
                and elicitation.get("content") == {"color": "red", "verbose": True, "count": 3, "tags": ["a", "b"], "level": "high"}
                and user_input.get("answers", {}).get("q1", {}).get("answers") == ["hello"]
                and url_elicitation == {"action": "accept"}
            )
            if ok:
                send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-form", "turn": {"id": "turn-1", "status": "completed", "items": []}}})
            else:
                send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "thread-form", "turn": {"id": "turn-1", "status": "failed", "items": [], "error": {"message": "unexpected responses " + json.dumps(responses)}}}})
            sys.exit(0)
"#,
    )
    .unwrap();
    let command = process::fake_cli(dir.path(), &python, &script);
    let backend_settings = settings().with_command(command);
    let interaction = Arc::new(FakeInteraction {
        requests: Mutex::new(Vec::new()),
    });
    let request = BackendTurnRequest::new(dir.path(), "hello")
        .with_permission_mode("trust")
        .with_interaction(Some(interaction.clone()));
    let mut session = crate::Session::new(crate::SessionId::generate());
    let outcome = crate::run_external_turn(
        &backend_settings,
        &request,
        &mut session,
        &crate::CancellationToken::default(),
        &mut |_| Ok(()),
    )
    .unwrap();
    assert_eq!(outcome, TurnEndReason::Completed);
    let requests = interaction.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let elicitation = requests
        .iter()
        .find(|request| matches!(request.origin, BackendFormOrigin::Elicitation { ref mode, .. } if mode == "form"))
        .unwrap();
    assert_eq!(elicitation.fields.len(), 5);
    let level = elicitation
        .fields
        .iter()
        .find(|field| field.id == "level")
        .unwrap();
    assert_eq!(level.default_value.as_deref(), Some("high"));
    let url_request = requests
        .iter()
        .find(|request| matches!(request.origin, BackendFormOrigin::Elicitation { ref mode, .. } if mode == "url"))
        .unwrap();
    assert_eq!(
        url_request.url.as_deref(),
        Some("https://example.com/oauth")
    );
    assert!(url_request.fields.is_empty());
    let color = elicitation
        .fields
        .iter()
        .find(|field| field.id == "color")
        .unwrap();
    assert_eq!(color.options, vec!["red".to_owned(), "blue".to_owned()]);
    assert!(color.required);
    let verbose = elicitation
        .fields
        .iter()
        .find(|field| field.id == "verbose")
        .unwrap();
    assert_eq!(verbose.options, vec!["true".to_owned(), "false".to_owned()]);
    let user_input = requests
        .iter()
        .find(|request| matches!(request.origin, BackendFormOrigin::UserInput))
        .unwrap();
    assert_eq!(user_input.fields.len(), 1);
    assert_eq!(user_input.fields[0].label, "Name");
    assert_eq!(user_input.fields[0].options, vec!["Alice".to_owned()]);
}
