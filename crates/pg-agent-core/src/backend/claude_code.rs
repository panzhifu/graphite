//! Claude Code CLI backend (`claude -p --output-format stream-json`).

use std::collections::HashMap;
use std::io::Write;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::{AgentError, AgentResult};
use crate::loop_engine::{TokenUsage, TurnEndReason};
use crate::vision::ModelImage;

use super::process;
use super::{
    AgentBackend, AgentBackendKind, AgentBackendSettings, BackendEvent, BackendSandboxMode,
    BackendTurnRequest,
};

pub(super) struct ClaudeCodeBackend {
    settings: AgentBackendSettings,
}

impl ClaudeCodeBackend {
    pub(super) fn new(settings: AgentBackendSettings) -> Self {
        Self { settings }
    }
}

impl AgentBackend for ClaudeCodeBackend {
    fn kind(&self) -> AgentBackendKind {
        AgentBackendKind::ClaudeCode
    }

    fn run_turn(
        &self,
        request: &BackendTurnRequest,
        cancel: &CancellationToken,
        on_event: &mut dyn FnMut(BackendEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        if !request.workspace.is_dir() {
            return Err(AgentError::InvalidArguments(format!(
                "agent workspace does not exist: {}",
                request.workspace.display()
            )));
        }
        let program = self.settings.resolved_program()?;
        let args = build_args(&self.settings, request);
        let spawned = process::spawn(
            &program,
            &args,
            &request.workspace,
            request.command_wrapper.as_ref(),
            request.spawner.as_ref(),
        )?;
        let child = spawned.child.clone();
        let stderr = spawned.stderr_tail.clone();
        let stdin = Arc::new(Mutex::new(spawned.stdin));
        let lines = process::line_reader(spawned.stdout);
        write_claude_message(&stdin, &request.prompt, &request.images)?;
        let mut state = ClaudeState::default();
        loop {
            if cancel.is_cancelled() {
                process::kill(&child);
                return Err(AgentError::Cancelled);
            }
            if let Some(buffer) = &request.interjections {
                let items = buffer.drain();
                if !items.is_empty() {
                    for (_, input) in &items {
                        write_claude_message(
                            &stdin,
                            &crate::format_interjection(&input.text),
                            &input.images,
                        )?;
                    }
                    on_event(BackendEvent::InterjectionsDelivered(items))?;
                }
            }
            match lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    for event in parse_claude_line(&line, &mut state) {
                        on_event(event)?;
                    }
                    if state.stop_reason.is_some() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Ok(mut guard) = stdin.lock() {
            guard.take();
        }
        let status = process::wait_status(&child);
        if let Some(failure) = state.failure.take() {
            return Err(AgentError::Stream(failure));
        }
        if let Some(status) = status
            && status != 0
        {
            let tail = process::stderr_text(&stderr);
            return Err(AgentError::Stream(format!(
                "claude-code exited with status {status}: {tail}"
            )));
        }
        Ok(state.stop_reason.unwrap_or(TurnEndReason::Completed))
    }
}

fn claude_user_line(text: &str, images: &[ModelImage]) -> String {
    let mut content = vec![serde_json::json!({ "type": "text", "text": text })];
    for image in images {
        content.push(serde_json::json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": image.mime,
                "data": image.data
            }
        }));
    }
    serde_json::json!({
        "type": "user",
        "message": { "role": "user", "content": content }
    })
    .to_string()
}

fn write_claude_message(
    stdin: &Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    text: &str,
    images: &[ModelImage],
) -> AgentResult<()> {
    let line = claude_user_line(text, images);
    let mut guard = stdin.lock().unwrap_or_else(|error| error.into_inner());
    let stream = guard
        .as_mut()
        .ok_or_else(|| AgentError::Stream("claude-code stdin is closed".into()))?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

fn build_args(settings: &AgentBackendSettings, request: &BackendTurnRequest) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--verbose".into(),
    ];
    if let Some(model) = settings
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        args.push("--model".into());
        args.push(model.to_owned());
    }
    if let Some(session) = request
        .session_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        args.push("--resume".into());
        args.push(session.to_owned());
    }
    if let Some(system) = request
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        args.push("--append-system-prompt".into());
        args.push(system.to_owned());
    }
    let mode = claude_permission_mode(&request.permission_mode, request.sandbox_mode);
    args.push("--permission-mode".into());
    args.push(mode.into());
    if mode == "bypassPermissions" {
        args.push("--dangerously-skip-permissions".into());
    }
    if !request.mcp_servers.is_empty() {
        let mut servers = serde_json::Map::new();
        for server in &request.mcp_servers {
            let mut entry = serde_json::json!({
                "command": server.command,
                "args": server.args,
            });
            if !server.env.is_empty() {
                let env: serde_json::Map<String, serde_json::Value> = server
                    .env
                    .iter()
                    .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
                    .collect();
                entry["env"] = serde_json::Value::Object(env);
            }
            servers.insert(server.name.clone(), entry);
        }
        args.push("--mcp-config".into());
        args.push(serde_json::json!({ "mcpServers": servers }).to_string());
        for server in &request.mcp_servers {
            args.push("--allowedTools".into());
            args.push(format!("mcp__{}", server.name));
            let approval_bridge = server
                .args
                .iter()
                .any(|arg| arg == "--approval-addr" || arg.starts_with("--approval-addr="));
            if approval_bridge {
                args.push("--permission-prompt-tool".into());
                args.push(format!("mcp__{}__{}", server.name, "approve_permission"));
            }
        }
    }
    args.extend(settings.args.iter().cloned());
    args
}

fn claude_permission_mode(permission_mode: &str, sandbox: BackendSandboxMode) -> &'static str {
    if sandbox == BackendSandboxMode::ReadOnly {
        return "plan";
    }
    match permission_mode.trim().to_ascii_lowercase().as_str() {
        "yolo" => "bypassPermissions",
        "readonly" => "plan",
        "deny" => "default",
        _ => "acceptEdits",
    }
}

#[derive(Default)]
struct ClaudeState {
    streamed_text: bool,
    saw_text: bool,
    tool_names: HashMap<String, String>,
    failure: Option<String>,
    stop_reason: Option<TurnEndReason>,
}

fn parse_claude_line(line: &str, state: &mut ClaudeState) -> Vec<BackendEvent> {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    match value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "system" => {
            if value.get("subtype").and_then(Value::as_str) == Some("init")
                && let Some(id) = value.get("session_id").and_then(Value::as_str)
            {
                events.push(BackendEvent::SessionRef(id.to_owned()));
            }
        }
        "stream_event" => {
            let event = value.get("event").unwrap_or(&Value::Null);
            if event.get("type").and_then(Value::as_str) == Some("content_block_delta") {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta.get("text").and_then(Value::as_str) {
                            state.streamed_text = true;
                            state.saw_text = true;
                            events.push(BackendEvent::TextDelta(text.to_owned()));
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta.get("thinking").and_then(Value::as_str) {
                            events.push(BackendEvent::ReasoningDelta(text.to_owned()));
                        }
                    }
                    _ => {}
                }
            }
        }
        "assistant" => {
            for block in content_blocks(&value) {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") if !state.streamed_text => {
                        if let Some(text) = block.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            state.saw_text = true;
                            events.push(BackendEvent::TextDelta(text.to_owned()));
                        }
                    }
                    Some("thinking") if !state.streamed_text => {
                        if let Some(text) = block.get("thinking").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            events.push(BackendEvent::ReasoningDelta(text.to_owned()));
                        }
                    }
                    Some("tool_use") => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("call")
                            .to_owned();
                        let name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .to_owned();
                        let arguments = block.get("input").cloned().unwrap_or(Value::Null);
                        state.tool_names.insert(id.clone(), name.clone());
                        events.push(BackendEvent::ToolCall {
                            id,
                            name,
                            arguments,
                        });
                    }
                    _ => {}
                }
            }
        }
        "user" => {
            for block in content_blocks(&value) {
                if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                    continue;
                }
                let id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or("call")
                    .to_owned();
                let ok = !block
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let output = tool_result_text(block.get("content"));
                let name = state.tool_names.remove(&id);
                events.push(BackendEvent::ToolResult {
                    id,
                    name,
                    ok,
                    output,
                });
            }
        }
        "result" => {
            if let Some(id) = value.get("session_id").and_then(Value::as_str) {
                events.push(BackendEvent::SessionRef(id.to_owned()));
            }
            let subtype = value
                .get("subtype")
                .and_then(Value::as_str)
                .unwrap_or("success");
            let failed = value
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || subtype.starts_with("error");
            if failed {
                let message = value
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("claude-code reported an error")
                    .to_owned();
                state.failure = Some(message);
                state.stop_reason = Some(TurnEndReason::Error);
            } else {
                if !state.saw_text
                    && let Some(text) = value.get("result").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    state.saw_text = true;
                    events.push(BackendEvent::TextDelta(text.to_owned()));
                }
                if let Some(usage) = value.get("usage") {
                    events.push(BackendEvent::Usage(parse_claude_usage(usage)));
                }
                state.stop_reason = Some(TurnEndReason::Completed);
            }
        }
        "error" => {
            let message = value
                .get("message")
                .or_else(|| value.pointer("/error/message"))
                .and_then(Value::as_str)
                .unwrap_or("claude-code error")
                .to_owned();
            state.failure = Some(message);
            state.stop_reason = Some(TurnEndReason::Error);
        }
        _ => {}
    }
    events
}

fn content_blocks(value: &Value) -> Vec<Value> {
    value
        .pointer("/message/content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => block.get("text").and_then(Value::as_str).map(str::to_owned),
                Some("image") => Some("[image]".to_owned()),
                _ => block.as_str().map(str::to_owned),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn parse_claude_usage(value: &Value) -> TokenUsage {
    let field = |name: &str| {
        usize::try_from(value.get(name).and_then(Value::as_u64).unwrap_or(0)).unwrap_or(usize::MAX)
    };
    TokenUsage {
        input_tokens: field("input_tokens"),
        output_tokens: field("output_tokens"),
        cache_read_tokens: field("cache_read_input_tokens"),
        cache_write_tokens: field("cache_creation_input_tokens"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::BackendMcpServer;
    use super::*;

    fn settings() -> AgentBackendSettings {
        AgentBackendSettings::new(AgentBackendKind::ClaudeCode)
    }

    #[test]
    fn builds_stream_json_args_with_resume_and_system_prompt() {
        let mut request = BackendTurnRequest::new("/work", "hello")
            .with_permission_mode("trust")
            .with_sandbox_mode(BackendSandboxMode::WorkspaceWrite);
        request.session_ref = Some("sess-1".into());
        request.system_prompt = Some("be brief".into());
        let args = build_args(&settings().with_model(Some("sonnet".into())), &request);
        assert!(args.contains(&"-p".to_owned()));
        assert!(args.contains(&"stream-json".to_owned()));
        assert!(args.contains(&"--resume".to_owned()));
        assert!(args.contains(&"sess-1".to_owned()));
        assert!(args.contains(&"--append-system-prompt".to_owned()));
        assert!(args.contains(&"be brief".to_owned()));
        assert!(args.contains(&"acceptEdits".to_owned()));
        assert!(args.contains(&"sonnet".to_owned()));
    }

    #[test]
    fn streams_images_and_interjections_in_stream_json_messages() {
        assert_eq!(
            claude_user_line("hi", &[ModelImage::new("image/png", "aGVsbG8=")]),
            r#"{"message":{"content":[{"text":"hi","type":"text"},{"source":{"data":"aGVsbG8=","media_type":"image/png","type":"base64"},"type":"image"}],"role":"user"},"type":"user"}"#
        );
        let Some(python) = process::test_python() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_claude_images.py");
        std::fs::write(
            &script,
            r#"
import json, sys
first = json.loads(sys.stdin.readline())
blocks = first["message"]["content"]
assert any(block.get("type") == "image" for block in blocks)
second = json.loads(sys.stdin.readline())
text = next(block["text"] for block in second["message"]["content"] if block.get("type") == "text")
assert "interjection" in text
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
send({"type":"system","subtype":"init","session_id":"claude-img"})
send({"type":"assistant","message":{"content":[{"type":"text","text":"got image and interjection"}]}})
send({"type":"result","subtype":"success","session_id":"claude-img","usage":{"input_tokens":3,"output_tokens":2}})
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
            .with_images(vec![ModelImage::new("image/png", "aGVsbG8=")])
            .with_interjections(interjections);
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
        assert!(session.events().any(|event| matches!(
            event,
            crate::SessionEvent::Assistant { text } if text == "got image and interjection"
        )));
        assert!(session.events().any(|event| matches!(
            event,
            crate::SessionEvent::User { text } if text.contains("interjection note")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            crate::AgentStreamEvent::InterjectionsDelivered { items } if items.len() == 1
        )));
    }

    #[test]
    fn builds_mcp_config_and_allows_bridge_tools() {
        let request = BackendTurnRequest::new("/work", "hello").with_mcp_servers(vec![
            BackendMcpServer::new(
                "graphite",
                "/opt/graphite-company",
                vec!["company-mcp".into(), "--employee".into(), "GH-0001".into()],
            )
            .with_env(vec![("TOKEN".into(), "abc".into())]),
        ]);
        let args = build_args(&settings(), &request);
        let config_index = args
            .iter()
            .position(|arg| arg == "--mcp-config")
            .expect("mcp config flag");
        let config: serde_json::Value = serde_json::from_str(&args[config_index + 1]).unwrap();
        assert_eq!(
            config["mcpServers"]["graphite"]["command"],
            "/opt/graphite-company"
        );
        assert_eq!(config["mcpServers"]["graphite"]["args"][0], "company-mcp");
        assert_eq!(config["mcpServers"]["graphite"]["env"]["TOKEN"], "abc");
        assert!(args.contains(&"mcp__graphite".to_owned()));
    }

    #[test]
    fn passes_permission_prompt_tool_only_with_approval_bridge() {
        let server = BackendMcpServer::new(
            "graphite",
            "/opt/graphite-company",
            vec!["company-mcp".into()],
        );
        let args = build_args(
            &settings(),
            &BackendTurnRequest::new("/work", "hi").with_mcp_servers(vec![server]),
        );
        assert!(!args.contains(&"--permission-prompt-tool".to_owned()));

        let bridged = BackendMcpServer::new(
            "graphite",
            "/opt/graphite-company",
            vec![
                "company-mcp".into(),
                "--approval-addr".into(),
                "127.0.0.1:9000".into(),
            ],
        );
        let args = build_args(
            &settings(),
            &BackendTurnRequest::new("/work", "hi").with_mcp_servers(vec![bridged]),
        );
        let index = args
            .iter()
            .position(|arg| arg == "--permission-prompt-tool")
            .expect("permission prompt tool flag");
        assert_eq!(args[index + 1], "mcp__graphite__approve_permission");
    }

    #[test]
    fn permission_modes_map_to_claude_flags() {
        assert_eq!(
            claude_permission_mode("yolo", BackendSandboxMode::WorkspaceWrite),
            "bypassPermissions"
        );
        assert_eq!(
            claude_permission_mode("trust", BackendSandboxMode::WorkspaceWrite),
            "acceptEdits"
        );
        assert_eq!(
            claude_permission_mode("readonly", BackendSandboxMode::WorkspaceWrite),
            "plan"
        );
        assert_eq!(
            claude_permission_mode("trust", BackendSandboxMode::ReadOnly),
            "plan"
        );
        assert_eq!(
            claude_permission_mode("deny", BackendSandboxMode::WorkspaceWrite),
            "default"
        );
    }

    #[test]
    fn parses_text_tool_result_and_usage() {
        let mut state = ClaudeState::default();
        let init = parse_claude_line(
            r#"{"type":"system","subtype":"init","session_id":"sess-9"}"#,
            &mut state,
        );
        assert!(matches!(&init[0], BackendEvent::SessionRef(id) if id == "sess-9"));

        let assistant = parse_claude_line(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hel"},{"type":"tool_use","id":"tu-1","name":"Bash","input":{"command":"ls"}}]}}"#,
            &mut state,
        );
        assert!(matches!(&assistant[0], BackendEvent::TextDelta(text) if text == "Hel"));
        assert!(matches!(
            &assistant[1],
            BackendEvent::ToolCall { id, name, arguments }
                if id == "tu-1" && name == "Bash" && arguments["command"] == "ls"
        ));

        let result = parse_claude_line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-1","content":[{"type":"text","text":"ok"}]}]}}"#,
            &mut state,
        );
        assert!(matches!(
            &result[0],
            BackendEvent::ToolResult { id, name: Some(name), ok: true, output }
                if id == "tu-1" && name == "Bash" && output == "ok"
        ));

        let final_line = parse_claude_line(
            r#"{"type":"result","subtype":"success","session_id":"sess-9","usage":{"input_tokens":10,"output_tokens":3,"cache_read_input_tokens":4,"cache_creation_input_tokens":2}}"#,
            &mut state,
        );
        assert!(matches!(&final_line[0], BackendEvent::SessionRef(id) if id == "sess-9"));
        assert!(matches!(
            &final_line[1],
            BackendEvent::Usage(usage)
                if usage.input_tokens == 10 && usage.output_tokens == 3 && usage.cache_read_tokens == 4 && usage.cache_write_tokens == 2
        ));
        assert_eq!(state.stop_reason, Some(TurnEndReason::Completed));

        let failed = parse_claude_line(
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom"}"#,
            &mut state,
        );
        assert!(failed.is_empty());
        assert_eq!(state.failure.as_deref(), Some("boom"));
        assert_eq!(state.stop_reason, Some(TurnEndReason::Error));
    }

    #[test]
    fn stream_event_deltas_suppress_duplicate_assistant_text() {
        let mut state = ClaudeState::default();
        let delta = parse_claude_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}"#,
            &mut state,
        );
        assert!(matches!(&delta[0], BackendEvent::TextDelta(text) if text == "Hi"));
        let assistant = parse_claude_line(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}]}}"#,
            &mut state,
        );
        assert!(assistant.is_empty());
        let thinking = parse_claude_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hmm"}}}"#,
            &mut state,
        );
        assert!(matches!(&thinking[0], BackendEvent::ReasoningDelta(text) if text == "hmm"));
    }

    #[test]
    fn result_text_is_fallback_when_no_assistant_text_arrived() {
        let mut state = ClaudeState::default();
        let events = parse_claude_line(
            r#"{"type":"result","subtype":"success","result":"final answer","usage":{"input_tokens":1,"output_tokens":1}}"#,
            &mut state,
        );
        assert!(
            events.iter().any(
                |event| matches!(event, BackendEvent::TextDelta(text) if text == "final answer")
            )
        );
    }

    #[test]
    fn round_trips_with_fake_claude_cli() {
        let Some(python) = process::test_python() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_claude.py");
        std::fs::write(
            &script,
            r#"
import json, sys
message = json.loads(sys.stdin.readline())
blocks = message["message"]["content"]
prompt = next(block["text"] for block in blocks if block.get("type") == "text")
args = sys.argv[1:]
assert "-p" in args and "--output-format" in args and "--input-format" in args
assert "--permission-mode" in args and "acceptEdits" in args
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
send({"type":"system","subtype":"init","session_id":"claude-sess"})
send({"type":"assistant","message":{"content":[{"type":"text","text":"reply: " + prompt.strip()}]}})
send({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}})
send({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}})
send({"type":"result","subtype":"success","session_id":"claude-sess","usage":{"input_tokens":7,"output_tokens":2}})
"#,
        )
        .unwrap();
        let command = process::fake_cli(dir.path(), &python, &script);
        let settings =
            AgentBackendSettings::new(AgentBackendKind::ClaudeCode).with_command(command);
        let request = BackendTurnRequest::new(dir.path(), "hello");
        let mut session = crate::Session::new(crate::SessionId::generate());
        let mut events = Vec::new();
        let outcome = crate::run_external_turn(
            &settings,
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
        assert_eq!(
            session.latest_backend_session("claude-code"),
            Some("claude-sess")
        );
        assert!(session.events().any(|event| matches!(
            event,
            crate::SessionEvent::Assistant { text } if text == "reply: hello"
        )));
        assert!(session.events().any(|event| matches!(
            event,
            crate::SessionEvent::ToolCall { name, .. } if name == "Bash"
        )));
        assert!(session.events().any(|event| matches!(
            event,
            crate::SessionEvent::ToolResult { ok: true, output, .. } if output == "ok"
        )));
        assert!(session.events().any(|event| matches!(
            event,
            crate::SessionEvent::Usage {
                input_tokens: 7,
                output_tokens: 2,
                ..
            }
        )));
    }
}
