//! Codex CLI backend using `codex app-server` JSON-RPC over stdio.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::cancel::CancellationToken;
use crate::error::{AgentError, AgentResult};
use crate::loop_engine::{TokenUsage, TurnEndReason};

use super::process;
use super::{
    AgentBackend, AgentBackendKind, AgentBackendSettings, BackendEvent, BackendSandboxMode,
    BackendTurnRequest,
};

pub(super) struct CodexBackend {
    settings: AgentBackendSettings,
}

impl CodexBackend {
    pub(super) fn new(settings: AgentBackendSettings) -> Self {
        Self { settings }
    }
}

impl AgentBackend for CodexBackend {
    fn kind(&self) -> AgentBackendKind {
        AgentBackendKind::Codex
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
        let args = build_app_server_args(&self.settings, request);
        let spawned = process::spawn(
            &program,
            &args,
            &request.workspace,
            request.command_wrapper.as_ref(),
            request.spawner.as_ref(),
        )?;
        let child = spawned.child.clone();
        let lines = process::line_reader(spawned.stdout);
        let image_dir = tempfile::tempdir()?;
        let mut client = CodexClient {
            stdin: Arc::new(Mutex::new(spawned.stdin)),
            incoming: lines,
            child: child.clone(),
            stderr: spawned.stderr_tail.clone(),
            cancel,
            request,
            on_event,
            next_id: 0,
            thread_id: None,
            turn_id: None,
            image_dir,
            image_sequence: 0,
            streamed_text: false,
            streamed_reasoning: false,
            open_tools: HashSet::new(),
            usage: None,
            failure: None,
            completed: None,
        };
        let result = run_session(&mut client, &self.settings, request);
        client.close_stdin();
        process::shutdown(&child, Duration::from_millis(300));
        result
    }
}

fn run_session(
    client: &mut CodexClient<'_>,
    settings: &AgentBackendSettings,
    request: &BackendTurnRequest,
) -> AgentResult<TurnEndReason> {
    let workspace = request.workspace.to_string_lossy().into_owned();
    client.request(
        "initialize",
        json!({
            "clientInfo": {
                "name": "graphite",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )?;
    client.notify("initialized")?;
    let previous = request
        .session_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let thread_id = if let Some(previous) = previous {
        match client.request(
            "thread/resume",
            thread_params(settings, request, &workspace, Some(previous)),
        ) {
            Ok(result) => extract_thread_id(&result).unwrap_or_else(|| previous.to_owned()),
            Err(_) => start_thread(client, settings, request, &workspace)?,
        }
    } else {
        start_thread(client, settings, request, &workspace)?
    };
    client.thread_id = Some(thread_id.clone());
    client.emit(BackendEvent::SessionRef(thread_id.clone()))?;
    let input = codex_turn_input(
        &request.prompt,
        &request.images,
        client.image_dir.path(),
        &mut client.image_sequence,
    )?;
    let response = client.request(
        "turn/start",
        json!({
            "threadId": thread_id,
            "input": input
        }),
    )?;
    client.turn_id = extract_turn_id(&response);
    client.pump_turn()
}

fn start_thread(
    client: &mut CodexClient<'_>,
    settings: &AgentBackendSettings,
    request: &BackendTurnRequest,
    workspace: &str,
) -> AgentResult<String> {
    let result = client.request(
        "thread/start",
        thread_params(settings, request, workspace, None),
    )?;
    extract_thread_id(&result)
        .ok_or_else(|| AgentError::Stream("codex thread/start returned no thread id".into()))
}

fn extract_thread_id(result: &Value) -> Option<String> {
    result
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .or_else(|| result.get("threadId").and_then(Value::as_str))
        .map(str::to_owned)
}

fn extract_turn_id(result: &Value) -> Option<String> {
    result
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn thread_params(
    settings: &AgentBackendSettings,
    request: &BackendTurnRequest,
    workspace: &str,
    resume_thread: Option<&str>,
) -> Value {
    let mut params = serde_json::Map::new();
    if let Some(thread) = resume_thread {
        params.insert("threadId".into(), json!(thread));
    }
    params.insert("cwd".into(), json!(workspace));
    params.insert("approvalPolicy".into(), json!("on-request"));
    params.insert(
        "sandbox".into(),
        json!(codex_sandbox(
            request.sandbox_mode,
            &request.permission_mode
        )),
    );
    if let Some(model) = settings
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        params.insert("model".into(), json!(model));
    }
    if let Some(system) = request
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        params.insert("developerInstructions".into(), json!(system));
    }
    Value::Object(params)
}

fn build_app_server_args(
    settings: &AgentBackendSettings,
    request: &BackendTurnRequest,
) -> Vec<String> {
    let mut args: Vec<String> = vec!["app-server".into()];
    for server in &request.mcp_servers {
        let name = server.name.trim();
        if name.is_empty() {
            continue;
        }
        args.push("-c".into());
        args.push(format!(
            "mcp_servers.{name}.command={}",
            toml_string(&server.command)
        ));
        args.push("-c".into());
        let rendered_args = server
            .args
            .iter()
            .map(|value| toml_string(value))
            .collect::<Vec<_>>()
            .join(", ");
        args.push(format!("mcp_servers.{name}.args=[{rendered_args}]"));
        for (key, value) in &server.env {
            args.push("-c".into());
            args.push(format!(
                "mcp_servers.{name}.env.{key}={}",
                toml_string(value)
            ));
        }
    }
    args.extend(settings.args.iter().cloned());
    args
}

fn toml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{}\"", value.replace('"', "\\\"")))
}

fn codex_sandbox(sandbox: BackendSandboxMode, permission_mode: &str) -> &'static str {
    if permission_mode.trim().eq_ignore_ascii_case("readonly") {
        return "read-only";
    }
    match sandbox {
        BackendSandboxMode::ReadOnly => "read-only",
        BackendSandboxMode::WorkspaceWrite => "workspace-write",
        BackendSandboxMode::DangerFullAccess => "danger-full-access",
    }
}

mod client;
use client::{CodexClient, codex_turn_input};

fn json_id_matches(id: &Value, expected: u64) -> bool {
    match id {
        Value::Number(number) => number.as_u64() == Some(expected),
        Value::String(text) => text == &expected.to_string(),
        _ => false,
    }
}

fn reasoning_text(item: &Value) -> Option<String> {
    if let Some(text) = item.get("text").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(content) = item.get("content") {
        match content {
            Value::String(text) => return Some(text.clone()),
            Value::Array(values) => {
                let parts: Vec<String> = values
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect();
                if !parts.is_empty() {
                    return Some(parts.join("\n"));
                }
            }
            _ => {}
        }
    }
    if let Some(summary) = item.get("summary").and_then(Value::as_array) {
        let parts: Vec<String> = summary
            .iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect();
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    None
}

fn codex_tool_call_from_item(item: &Value) -> Option<(String, String, Value)> {
    let kind = item.get("type").and_then(Value::as_str)?;
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("item")
        .to_owned();
    let (name, arguments) = match kind {
        "commandExecution" => (
            "command_execution".to_owned(),
            json!({
                "command": item.get("command").cloned().unwrap_or(Value::Null),
                "cwd": item.get("cwd").cloned().unwrap_or(Value::Null),
            }),
        ),
        "fileChange" => (
            "file_change".to_owned(),
            json!({ "changes": item.get("changes").cloned().unwrap_or(Value::Null) }),
        ),
        "mcpToolCall" => (
            format!(
                "mcp.{}",
                item.get("tool")
                    .or_else(|| item.get("server"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
            ),
            item.get("arguments").cloned().unwrap_or(Value::Null),
        ),
        "webSearch" => (
            "web_search".to_owned(),
            json!({ "query": item.get("query").cloned().unwrap_or(Value::Null) }),
        ),
        "dynamicToolCall" => (
            item.get("tool")
                .and_then(Value::as_str)
                .unwrap_or("dynamic_tool")
                .to_owned(),
            item.get("arguments").cloned().unwrap_or(Value::Null),
        ),
        _ => return None,
    };
    Some((id, name, arguments))
}

fn codex_tool_result(item: &Value) -> (bool, String) {
    match item.get("type").and_then(Value::as_str).unwrap_or_default() {
        "commandExecution" => {
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let exit_code = item.get("exitCode").and_then(Value::as_i64);
            let failed = matches!(status, "failed" | "interrupted")
                || exit_code.is_some_and(|code| code != 0);
            let output = item
                .get("aggregatedOutput")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            (!failed, output)
        }
        "fileChange" => {
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            (
                !matches!(status, "failed" | "interrupted"),
                item.get("changes")
                    .cloned()
                    .unwrap_or(Value::Null)
                    .to_string(),
            )
        }
        "mcpToolCall" => {
            let error = item.get("error");
            let ok = error.is_none_or(Value::is_null);
            let output = if ok {
                item.get("result")
                    .map(|value| match value.as_str() {
                        Some(text) => text.to_owned(),
                        None => value.to_string(),
                    })
                    .unwrap_or_default()
            } else {
                error.map(Value::to_string).unwrap_or_default()
            };
            (ok, output)
        }
        "webSearch" => (
            true,
            item.get("results")
                .or_else(|| item.get("query"))
                .cloned()
                .unwrap_or(Value::Null)
                .to_string(),
        ),
        "dynamicToolCall" => {
            let ok = item
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| item.get("status").and_then(Value::as_str) != Some("failed"));
            let output = item
                .get("contentItems")
                .cloned()
                .unwrap_or(Value::Null)
                .to_string();
            (ok, output)
        }
        _ => (true, String::new()),
    }
}

fn parse_codex_usage(value: &Value) -> TokenUsage {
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
        cache_read_tokens: field(&["cachedInputTokens", "cached_input_tokens"]),
        cache_write_tokens: field(&["cacheWriteInputTokens", "cache_write_input_tokens"]),
    }
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
