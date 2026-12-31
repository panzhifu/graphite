//! Generic Agent Client Protocol (ACP) backend over newline-delimited JSON-RPC.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::cancel::CancellationToken;
use crate::error::{AgentError, AgentResult};
use crate::loop_engine::{TokenUsage, TurnEndReason};
use crate::permission::ApprovalResolver;

use super::process;
use super::{
    AgentBackend, AgentBackendKind, AgentBackendSettings, BackendChildHandle, BackendEvent,
    BackendTurnRequest,
};

pub(super) struct AcpBackend {
    settings: AgentBackendSettings,
}

impl AcpBackend {
    pub(super) fn new(settings: AgentBackendSettings) -> Self {
        Self { settings }
    }
}

impl AgentBackend for AcpBackend {
    fn kind(&self) -> AgentBackendKind {
        AgentBackendKind::Acp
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
        let spawned = process::spawn(
            &program,
            &self.settings.args,
            &request.workspace,
            request.command_wrapper.as_ref(),
            request.spawner.as_ref(),
        )?;
        let child = spawned.child.clone();
        let incoming = json_line_reader(spawned.stdout);
        let mut client = AcpClient {
            stdin: Arc::new(Mutex::new(spawned.stdin)),
            incoming,
            child: child.clone(),
            stderr: spawned.stderr_tail.clone(),
            cancel,
            approval: request.approval.clone(),
            on_event,
            next_id: 0,
            session_id: None,
            tool_names: HashMap::new(),
        };
        let result = run_session(&mut client, request);
        client.close_stdin();
        process::shutdown(&child, Duration::from_millis(300));
        result
    }
}

fn run_session(
    client: &mut AcpClient<'_>,
    request: &BackendTurnRequest,
) -> AgentResult<TurnEndReason> {
    let workspace = request.workspace.to_string_lossy().into_owned();
    client.request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
                "auth": { "terminal": false }
            },
            "clientInfo": {
                "name": "graphite",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )?;
    let session_id = if let Some(previous) = request
        .session_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let load = client.request(
            "session/load",
            json!({
                "sessionId": previous,
                "cwd": workspace,
                "mcpServers": acp_mcp_servers(request),
            }),
        );
        match load {
            Ok(_) => previous.to_owned(),
            Err(_) => create_session(client, &workspace, request)?,
        }
    } else {
        create_session(client, &workspace, request)?
    };
    client.session_id = Some(session_id.clone());
    client.emit(BackendEvent::SessionRef(session_id.clone()))?;
    let response = client.request(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": acp_prompt(request)
        }),
    )?;
    let mut end = TurnEndReason::Completed;
    match response
        .get("stopReason")
        .and_then(Value::as_str)
        .unwrap_or("end_turn")
    {
        "end_turn" => {}
        "cancelled" => return Err(AgentError::Cancelled),
        "max_turn_requests" => end = TurnEndReason::MaxSteps,
        "max_tokens" => end = TurnEndReason::ContextOverflow,
        "refusal" => {
            return Err(AgentError::Stream(
                "acp agent refused the prompt turn".into(),
            ));
        }
        other => {
            return Err(AgentError::Stream(format!(
                "acp agent returned unsupported stopReason `{other}`"
            )));
        }
    }
    if let Some(usage) = response.get("usage")
        && !usage.is_null()
    {
        client.emit(BackendEvent::Usage(parse_acp_usage(usage)))?;
    }
    Ok(end)
}

fn create_session(
    client: &mut AcpClient<'_>,
    workspace: &str,
    request: &BackendTurnRequest,
) -> AgentResult<String> {
    let response = client.request(
        "session/new",
        json!({
            "cwd": workspace,
            "mcpServers": acp_mcp_servers(request),
        }),
    )?;
    response
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| AgentError::Stream("acp session/new returned no sessionId".into()))
}

fn acp_prompt(request: &BackendTurnRequest) -> Value {
    let mut blocks = vec![json!({ "type": "text", "text": combined_prompt(request) })];
    for image in &request.images {
        blocks.push(json!({
            "type": "image",
            "data": image.data,
            "mimeType": image.mime
        }));
    }
    Value::Array(blocks)
}

fn acp_mcp_servers(request: &BackendTurnRequest) -> Value {
    Value::Array(
        request
            .mcp_servers
            .iter()
            .filter(|server| !server.name.trim().is_empty())
            .map(|server| {
                let env: Vec<Value> = server
                    .env
                    .iter()
                    .map(|(key, value)| json!({ "name": key, "value": value }))
                    .collect();
                json!({
                    "name": server.name,
                    "command": server.command,
                    "args": server.args,
                    "env": env,
                })
            })
            .collect(),
    )
}

fn combined_prompt(request: &BackendTurnRequest) -> String {
    match request
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(system) => format!("{system}\n\n{}", request.prompt),
        None => request.prompt.clone(),
    }
}

fn json_line_reader(stdout: Box<dyn Read + Send>) -> Receiver<Value> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
                        && tx.send(value).is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
    rx
}

struct AcpClient<'a> {
    stdin: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    incoming: Receiver<Value>,
    child: Arc<Mutex<Box<dyn BackendChildHandle>>>,
    stderr: Arc<Mutex<String>>,
    cancel: &'a CancellationToken,
    approval: Option<Arc<dyn ApprovalResolver>>,
    on_event: &'a mut dyn FnMut(BackendEvent) -> AgentResult<()>,
    next_id: u64,
    session_id: Option<String>,
    tool_names: HashMap<String, String>,
}

impl AcpClient<'_> {
    fn send(&self, message: &Value) -> AgentResult<()> {
        let text = serde_json::to_string(message)?;
        let mut guard = self.stdin.lock().unwrap_or_else(|error| error.into_inner());
        let stdin = guard
            .as_mut()
            .ok_or_else(|| AgentError::Stream("acp agent stdin is closed".into()))?;
        stdin.write_all(text.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    }

    fn close_stdin(&self) {
        if let Ok(mut guard) = self.stdin.lock() {
            guard.take();
        }
    }

    fn emit(&mut self, event: BackendEvent) -> AgentResult<()> {
        (self.on_event)(event)
    }

    fn request(&mut self, method: &str, params: Value) -> AgentResult<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        self.wait_for(id, method)
    }

    fn wait_for(&mut self, id: u64, method: &str) -> AgentResult<Value> {
        loop {
            if self.cancel.is_cancelled() {
                if let Some(session_id) = self.session_id.clone() {
                    let _ = self.send(&json!({
                        "jsonrpc": "2.0",
                        "method": "session/cancel",
                        "params": { "sessionId": session_id }
                    }));
                }
                process::kill(&self.child);
                return Err(AgentError::Cancelled);
            }
            match self.incoming.recv_timeout(Duration::from_millis(50)) {
                Ok(message) => {
                    if let Some(result) = self.handle_message(message, id, method)? {
                        return Ok(result);
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    let tail = process::stderr_text(&self.stderr);
                    return Err(AgentError::Stream(format!(
                        "acp agent exited before answering {method}: {tail}"
                    )));
                }
            }
        }
    }

    fn handle_message(
        &mut self,
        message: Value,
        expected_id: u64,
        method: &str,
    ) -> AgentResult<Option<Value>> {
        if let Some(rpc_method) = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned)
        {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            if let Some(request_id) = message.get("id").cloned() {
                let response = self.answer_request(request_id, &rpc_method, &params);
                self.send(&response)?;
            } else {
                self.handle_notification(&rpc_method, &params)?;
            }
            return Ok(None);
        }
        if let Some(id) = message.get("id")
            && json_id_matches(id, expected_id)
        {
            if let Some(error) = message.get("error") {
                return Err(AgentError::Stream(format!("acp {method} failed: {error}")));
            }
            return Ok(Some(message.get("result").cloned().unwrap_or(Value::Null)));
        }
        Ok(None)
    }

    fn handle_notification(&mut self, method: &str, params: &Value) -> AgentResult<()> {
        if method != "session/update" {
            return Ok(());
        }
        let Some(update) = params.get("update") else {
            return Ok(());
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "agent_message_chunk" => {
                if let Some(text) = update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                {
                    self.emit(BackendEvent::TextDelta(text.to_owned()))?;
                }
            }
            "agent_thought_chunk" => {
                if let Some(text) = update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                {
                    self.emit(BackendEvent::ReasoningDelta(text.to_owned()))?;
                }
            }
            "tool_call" => {
                let id = update
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("acp-tool")
                    .to_owned();
                let name = update
                    .get("title")
                    .or_else(|| update.get("name"))
                    .or_else(|| update.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_owned();
                let arguments = update
                    .get("rawInput")
                    .cloned()
                    .unwrap_or_else(|| json!({ "title": name }));
                self.tool_names.insert(id.clone(), name.clone());
                self.emit(BackendEvent::ToolCall {
                    id,
                    name,
                    arguments,
                })?;
            }
            "tool_call_update" => {
                let status = update
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if matches!(status, "completed" | "failed") {
                    let id = update
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("acp-tool")
                        .to_owned();
                    let name = self.tool_names.remove(&id).or_else(|| {
                        update
                            .get("title")
                            .or_else(|| update.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    });
                    let output = tool_output(update);
                    self.emit(BackendEvent::ToolResult {
                        id,
                        name,
                        ok: status == "completed",
                        output,
                    })?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn answer_request(&self, request_id: Value, method: &str, params: &Value) -> Value {
        if method == "session/request_permission" {
            return permission_response(request_id, params, self.approval.as_deref(), self.cancel);
        }
        json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "error": {
                "code": -32601,
                "message": format!("method not supported by Graphite ACP client: {method}")
            }
        })
    }
}

fn json_id_matches(id: &Value, expected: u64) -> bool {
    match id {
        Value::Number(number) => number.as_u64() == Some(expected),
        Value::String(text) => text == &expected.to_string(),
        _ => false,
    }
}

fn permission_response(
    request_id: Value,
    params: &Value,
    approval: Option<&dyn ApprovalResolver>,
    cancel: &CancellationToken,
) -> Value {
    let cancelled = || {
        json!({
            "jsonrpc": "2.0",
            "id": request_id.clone(),
            "result": { "outcome": { "outcome": "cancelled" } }
        })
    };
    if cancel.is_cancelled() {
        return cancelled();
    }
    let tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
    let name = tool_call
        .get("title")
        .or_else(|| tool_call.get("name"))
        .or_else(|| tool_call.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("acp.tool")
        .to_owned();
    let arguments = tool_call
        .get("rawInput")
        .cloned()
        .unwrap_or_else(|| tool_call.clone());
    let allowed =
        approval.is_some_and(|approval| approval.approve(&name, &arguments).unwrap_or(false));
    if cancel.is_cancelled() {
        return cancelled();
    }
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    match pick_option(&options, allowed) {
        Some(option_id) => json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {
                "outcome": { "outcome": "selected", "optionId": option_id }
            }
        }),
        None => cancelled(),
    }
}

fn pick_option(options: &[Value], allowed: bool) -> Option<String> {
    let kinds: &[&str] = if allowed {
        &["allow_once", "allow_always"]
    } else {
        &["reject_once", "reject_always"]
    };
    let prefix = if allowed { "allow" } else { "reject" };
    let found = options
        .iter()
        .find(|option| {
            option
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|kind| kinds.contains(&kind))
        })
        .or_else(|| {
            options.iter().find(|option| {
                option
                    .get("kind")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.starts_with(prefix))
            })
        })?;
    found
        .get("optionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn tool_output(update: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(blocks) = update.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("content") => {
                    if let Some(text) = block
                        .pointer("/content/text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        parts.push(text.to_owned());
                    }
                }
                Some("diff") => {
                    let path = block.get("path").and_then(Value::as_str).unwrap_or("diff");
                    parts.push(format!("diff: {path}"));
                }
                Some("terminal") => {
                    let terminal = block
                        .get("terminalId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    parts.push(format!("terminal: {terminal}"));
                }
                _ => {
                    if let Some(text) = block.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        parts.push(text.to_owned());
                    }
                }
            }
        }
    }
    if parts.is_empty()
        && let Some(raw) = update.get("rawOutput").filter(|value| !value.is_null())
    {
        parts.push(match raw.as_str() {
            Some(text) => text.to_owned(),
            None => raw.to_string(),
        });
    }
    parts.join("\n")
}

fn parse_acp_usage(value: &Value) -> TokenUsage {
    let field = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| value.get(*name).and_then(Value::as_u64))
            .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
            .unwrap_or(0)
    };
    TokenUsage {
        input_tokens: field(&["inputTokens", "input_tokens"]),
        output_tokens: field(&["outputTokens", "output_tokens"]),
        cache_read_tokens: field(&["cachedReadTokens", "cached_read_tokens", "cacheReadTokens"]),
        cache_write_tokens: field(&[
            "cachedWriteTokens",
            "cached_write_tokens",
            "cacheWriteTokens",
        ]),
    }
}

#[cfg(test)]
#[path = "acp_tests.rs"]
mod tests;
