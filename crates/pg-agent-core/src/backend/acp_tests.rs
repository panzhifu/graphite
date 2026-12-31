use super::*;

use crate::{AllowAllApproval, Session, SessionEvent, SessionId, run_external_turn};

fn settings(python: &str, script: &std::path::Path) -> AgentBackendSettings {
    AgentBackendSettings::new(AgentBackendKind::Acp)
        .with_command(python)
        .with_args(vec!["-u".into(), script.to_string_lossy().into_owned()])
}

#[test]
fn builds_acp_mcp_server_list() {
    let request = BackendTurnRequest::new("/work", "hello").with_mcp_servers(vec![
        super::super::BackendMcpServer::new(
            "graphite",
            "/opt/graphite-company",
            vec!["company-mcp".into()],
        )
        .with_env(vec![("TOKEN".into(), "abc".into())]),
    ]);
    let servers = acp_mcp_servers(&request);
    assert_eq!(servers.as_array().unwrap().len(), 1);
    assert_eq!(servers[0]["name"], "graphite");
    assert_eq!(servers[0]["command"], "/opt/graphite-company");
    assert_eq!(servers[0]["args"][0], "company-mcp");
    assert_eq!(servers[0]["env"][0]["name"], "TOKEN");
    assert_eq!(servers[0]["env"][0]["value"], "abc");
}

#[test]
fn picks_allow_and_reject_options() {
    let options = vec![
        json!({"optionId": "a", "kind": "allow_once"}),
        json!({"optionId": "r", "kind": "reject_once"}),
    ];
    assert_eq!(pick_option(&options, true).as_deref(), Some("a"));
    assert_eq!(pick_option(&options, false).as_deref(), Some("r"));
    let custom = vec![json!({"optionId": "a2", "kind": "allow_always"})];
    assert_eq!(pick_option(&custom, true).as_deref(), Some("a2"));
    assert_eq!(pick_option(&custom, false), None);
    assert_eq!(pick_option(&[], true), None);
}

#[test]
fn parses_usage_and_tool_output() {
    let usage = parse_acp_usage(&json!({
        "totalTokens": 16,
        "inputTokens": 10,
        "outputTokens": 6,
        "cachedReadTokens": 3,
        "cachedWriteTokens": 1
    }));
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 6);
    assert_eq!(usage.cache_read_tokens, 3);
    assert_eq!(usage.cache_write_tokens, 1);

    let update = json!({
        "content": [
            {"type": "content", "content": {"type": "text", "text": "line"}},
            {"type": "diff", "path": "src/lib.rs"}
        ]
    });
    let output = tool_output(&update);
    assert!(output.contains("line"));
    assert!(output.contains("src/lib.rs"));
    assert_eq!(
        tool_output(&json!({"rawOutput": {"ok": true}})),
        "{\"ok\":true}"
    );
}

#[test]
fn round_trips_with_fake_acp_agent() {
    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake_acp.py");
    std::fs::write(
            &script,
            r#"
import json, sys

session_id = "fake-session-1"
prompt_id = None
pending_perm = None

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    msg_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"sessionId": session_id}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": msg_id, "error": {"code": -32601, "message": "load unsupported"}})
    elif method == "session/prompt":
        prompt_id = msg_id
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session_id, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hello "}}}})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session_id, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "from acp"}}}})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session_id, "update": {"sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "Run ls", "kind": "execute", "rawInput": {"command": "ls"}}}})
        send({"jsonrpc": "2.0", "id": "perm-1", "method": "session/request_permission", "params": {"sessionId": session_id, "toolCall": {"toolCallId": "tc-1", "title": "Run ls"}, "options": [{"optionId": "allow-1", "name": "Allow", "kind": "allow_once"}, {"optionId": "reject-1", "name": "Reject", "kind": "reject_once"}]}})
        pending_perm = "perm-1"
    elif pending_perm is not None and str(msg_id) == pending_perm and "result" in msg:
        outcome = msg["result"]["outcome"]
        ok = outcome.get("outcome") == "selected" and outcome.get("optionId") == "allow-1"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session_id, "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "completed" if ok else "failed", "content": [{"type": "content", "content": {"type": "text", "text": "allowed" if ok else "denied"}}]}}})
        send({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "end_turn", "usage": {"inputTokens": 10, "outputTokens": 4, "cachedReadTokens": 2}}})
        sys.exit(0)
"#,
        )
        .unwrap();
    let mut request = BackendTurnRequest::new(dir.path(), "hi there")
        .with_usage("acp-test", 100_000)
        .with_approval(Some(Arc::new(AllowAllApproval)));
    request.system_prompt = Some("system".into());
    let mut session = Session::new(SessionId::generate());
    let mut events = Vec::new();
    let outcome = run_external_turn(
        &settings(&python, &script),
        &request,
        &mut session,
        &CancellationToken::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(outcome, TurnEndReason::Completed);
    assert_eq!(
        session.latest_backend_session("acp"),
        Some("fake-session-1")
    );
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::Assistant { text } if text == "hello from acp"
    )));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolCall { name, .. } if name == "Run ls"
    )));
    assert!(session.events().any(|event| matches!(
            event,
            SessionEvent::ToolResult { name, ok: true, output, .. } if name == "Run ls" && output == "allowed"
        )));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::Usage {
            input_tokens: 10,
            output_tokens: 4,
            ..
        }
    )));
}

#[test]
fn cancels_a_running_acp_turn() {
    let Some(python) = process::test_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hang_acp.py");
    std::fs::write(
        &script,
        r#"
import json, sys, time

session_id = "hang-session"
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    msg_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"protocolVersion": 1}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"sessionId": session_id}})
    elif method == "session/prompt":
        time.sleep(30)
"#,
    )
    .unwrap();
    let cancel = CancellationToken::default();
    let worker = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        worker.cancel();
    });
    let request = BackendTurnRequest::new(dir.path(), "hi");
    let mut session = Session::new(SessionId::generate());
    let mut events = Vec::new();
    let error = run_external_turn(
        &settings(&python, &script),
        &request,
        &mut session,
        &cancel,
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(error, AgentError::Cancelled));
}
