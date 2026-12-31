//! Codex app-server JSON-RPC client used by the Codex backend.

use std::collections::HashSet;
use std::io::Write;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::process;
use super::{BackendEvent, BackendTurnRequest};
use super::{
    codex_tool_call_from_item, codex_tool_result, json_id_matches, parse_codex_usage,
    reasoning_text,
};
use crate::backend::BackendChildHandle;
use crate::backend::{BackendFormField, BackendFormOrigin, BackendFormRequest};
use crate::cancel::CancellationToken;
use crate::error::{AgentError, AgentResult};
use crate::loop_engine::{TokenUsage, TurnEndReason};
use crate::vision::ModelImage;

pub(super) struct CodexClient<'a> {
    pub(super) stdin: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    pub(super) incoming: std::sync::mpsc::Receiver<String>,
    pub(super) child: Arc<Mutex<Box<dyn BackendChildHandle>>>,
    pub(super) stderr: Arc<Mutex<String>>,
    pub(super) cancel: &'a CancellationToken,
    pub(super) request: &'a BackendTurnRequest,
    pub(super) on_event: &'a mut dyn FnMut(BackendEvent) -> AgentResult<()>,
    pub(super) next_id: u64,
    pub(super) thread_id: Option<String>,
    pub(super) turn_id: Option<String>,
    pub(super) image_dir: tempfile::TempDir,
    pub(super) image_sequence: usize,
    pub(super) streamed_text: bool,
    pub(super) streamed_reasoning: bool,
    pub(super) open_tools: HashSet<String>,
    pub(super) usage: Option<TokenUsage>,
    pub(super) failure: Option<String>,
    pub(super) completed: Option<Result<TurnEndReason, String>>,
}

impl CodexClient<'_> {
    fn send(&self, message: &Value) -> AgentResult<()> {
        let text = serde_json::to_string(message)?;
        let mut guard = self.stdin.lock().unwrap_or_else(|error| error.into_inner());
        let stdin = guard
            .as_mut()
            .ok_or_else(|| AgentError::Stream("codex app-server stdin is closed".into()))?;
        stdin.write_all(text.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    }

    pub(super) fn close_stdin(&self) {
        if let Ok(mut guard) = self.stdin.lock() {
            guard.take();
        }
    }

    pub(super) fn emit(&mut self, event: BackendEvent) -> AgentResult<()> {
        (self.on_event)(event)
    }

    pub(super) fn notify(&self, method: &str) -> AgentResult<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method }))
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> AgentResult<Value> {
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
                process::kill(&self.child);
                return Err(AgentError::Cancelled);
            }
            match self.incoming.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    if let Some(result) = self.handle_message(message, Some((id, method)))? {
                        return Ok(result);
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    let tail = process::stderr_text(&self.stderr);
                    return Err(AgentError::Stream(format!(
                        "codex app-server exited before answering {method}: {tail}"
                    )));
                }
            }
        }
    }

    pub(super) fn pump_turn(&mut self) -> AgentResult<TurnEndReason> {
        loop {
            if let Some(completed) = self.completed.take() {
                return completed.map_err(AgentError::Stream);
            }
            if self.cancel.is_cancelled() {
                process::kill(&self.child);
                return Err(AgentError::Cancelled);
            }
            self.poll_interjections()?;
            match self.incoming.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    self.handle_message(message, None)?;
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    if let Some(completed) = self.completed.take() {
                        return completed.map_err(AgentError::Stream);
                    }
                    let tail = process::stderr_text(&self.stderr);
                    return Err(AgentError::Stream(format!(
                        "codex app-server exited before turn completed: {tail}"
                    )));
                }
            }
        }
    }

    fn poll_interjections(&mut self) -> AgentResult<()> {
        let (Some(thread_id), Some(turn_id)) = (self.thread_id.clone(), self.turn_id.clone())
        else {
            return Ok(());
        };
        let Some(buffer) = self.request.interjections.as_ref() else {
            return Ok(());
        };
        let items = buffer.drain();
        if items.is_empty() {
            return Ok(());
        }
        let mut input = Vec::new();
        for (_, item) in &items {
            input.extend(codex_turn_input(
                &crate::format_interjection(&item.text),
                &item.images,
                self.image_dir.path(),
                &mut self.image_sequence,
            )?);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "turn/steer",
            "params": {
                "threadId": thread_id,
                "expectedTurnId": turn_id,
                "input": input
            }
        }))?;
        self.emit(BackendEvent::InterjectionsDelivered(items))
    }

    fn handle_message(
        &mut self,
        message: Value,
        expected: Option<(u64, &str)>,
    ) -> AgentResult<Option<Value>> {
        if let Some(method) = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned)
        {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            if let Some(request_id) = message.get("id").cloned() {
                let response = self.answer_request(request_id, &method, &params);
                self.send(&response)?;
            } else {
                self.handle_notification(&method, &params)?;
            }
            return Ok(None);
        }
        if let Some((id, method)) = expected
            && let Some(response_id) = message.get("id")
            && json_id_matches(response_id, id)
        {
            if let Some(error) = message.get("error") {
                return Err(AgentError::Stream(format!(
                    "codex app-server {method} failed: {error}"
                )));
            }
            return Ok(Some(message.get("result").cloned().unwrap_or(Value::Null)));
        }
        Ok(None)
    }

    fn answer_request(&self, request_id: Value, method: &str, params: &Value) -> Value {
        let reply =
            |result: Value| json!({ "jsonrpc": "2.0", "id": request_id.clone(), "result": result });
        match method {
            "item/commandExecution/requestApproval" => {
                let command = params
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut arguments = json!({ "command": command });
                if let Some(cwd) = params.get("cwd").and_then(Value::as_str) {
                    arguments["workspace"] = json!(cwd);
                }
                reply(json!({ "decision": self.decide("developer.shell", &arguments) }))
            }
            "item/fileChange/requestApproval" => {
                let arguments = json!({
                    "reason": params.get("reason").cloned().unwrap_or(Value::Null),
                    "item_id": params.get("itemId").cloned().unwrap_or(Value::Null),
                });
                reply(json!({ "decision": self.decide("codex.file_change", &arguments) }))
            }
            "item/permissions/requestApproval" => {
                let permissions = params.get("permissions").cloned().unwrap_or(json!({}));
                let decision = self.decide("codex.permissions", &permissions);
                if decision == "accept" {
                    reply(json!({ "permissions": permissions, "scope": "turn" }))
                } else {
                    reply(json!({ "permissions": {}, "scope": "turn" }))
                }
            }
            "execCommandApproval" => {
                let command = params
                    .get("command")
                    .and_then(Value::as_array)
                    .map(|parts| {
                        parts
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let mut arguments = json!({ "command": command });
                if let Some(cwd) = params.get("cwd").and_then(Value::as_str) {
                    arguments["workspace"] = json!(cwd);
                }
                let decision = self.decide("developer.shell", &arguments);
                reply(json!({ "decision": legacy_review_decision(decision) }))
            }
            "applyPatchApproval" => {
                let arguments = json!({
                    "file_changes": params.get("fileChanges").cloned().unwrap_or(Value::Null),
                    "reason": params.get("reason").cloned().unwrap_or(Value::Null),
                    "grant_root": params.get("grantRoot").cloned().unwrap_or(Value::Null),
                });
                let decision = self.decide("codex.file_change", &arguments);
                reply(json!({ "decision": legacy_review_decision(decision) }))
            }
            "mcpServer/elicitation/request" => {
                let mode = params.get("mode").and_then(Value::as_str).unwrap_or("form");
                let server = params
                    .get("serverName")
                    .and_then(Value::as_str)
                    .unwrap_or("mcp")
                    .to_owned();
                let message = params
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("MCP server requests input")
                    .to_owned();
                let schema = params
                    .get("requestedSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if mode == "url" {
                    if let Some(interaction) = &self.request.interaction {
                        let url = params.get("url").and_then(Value::as_str).map(str::to_owned);
                        let request = BackendFormRequest {
                            origin: BackendFormOrigin::Elicitation {
                                server: server.clone(),
                                mode: mode.to_owned(),
                            },
                            title: format!("{server} 请求打开链接"),
                            description: message,
                            fields: Vec::new(),
                            url,
                        };
                        return match interaction.request_form(request) {
                            Ok(Some(_)) => reply(json!({ "action": "accept" })),
                            Ok(None) => reply(json!({ "action": "cancel" })),
                            Err(error) => error_reply(request_id, error.to_string()),
                        };
                    }
                } else if let Some(interaction) = &self.request.interaction {
                    let fields = elicitation_form_fields(&schema);
                    let request = BackendFormRequest {
                        origin: BackendFormOrigin::Elicitation {
                            server: server.clone(),
                            mode: mode.to_owned(),
                        },
                        title: format!("{server} 请求输入"),
                        description: message,
                        fields,
                        url: None,
                    };
                    return match interaction.request_form(request) {
                        Ok(Some(response)) => {
                            let content = elicitation_content(&schema, &response.values);
                            reply(json!({ "action": "accept", "content": content }))
                        }
                        Ok(None) => reply(json!({ "action": "cancel" })),
                        Err(error) => error_reply(request_id, error.to_string()),
                    };
                }
                let arguments = json!({
                    "server": server,
                    "message": message,
                    "mode": mode,
                });
                let decision = self.decide("codex.mcp_elicitation", &arguments);
                match decision {
                    "accept" if mode == "url" => reply(json!({ "action": "accept" })),
                    "accept" => reply(json!({ "action": "accept", "content": {} })),
                    "cancel" => reply(json!({ "action": "cancel" })),
                    _ => reply(json!({ "action": "decline" })),
                }
            }
            "item/tool/requestUserInput" => {
                let questions = params
                    .get("questions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if let Some(interaction) = &self.request.interaction {
                    let request = BackendFormRequest {
                        origin: BackendFormOrigin::UserInput,
                        title: "Codex 需要你的回答".into(),
                        description: String::new(),
                        fields: user_input_form_fields(&questions),
                        url: None,
                    };
                    match interaction.request_form(request) {
                        Ok(Some(response)) => {
                            reply(user_input_answers(&questions, &response.values))
                        }
                        Ok(None) => reply(json!({ "answers": {} })),
                        Err(error) => error_reply(request_id, error.to_string()),
                    }
                } else {
                    reply(json!({ "answers": {} }))
                }
            }
            "account/chatgptAuthTokens/refresh" => error_reply(
                request_id,
                "Graphite 不托管 ChatGPT 登录令牌，请使用 `codex login` 登录本机 Codex CLI".into(),
            ),
            "attestation/generate" => {
                error_reply(request_id, "Graphite 客户端不提供 attestation token".into())
            }
            "item/tool/call" => {
                let tool = params.get("tool").and_then(Value::as_str).unwrap_or("tool");
                reply(json!({
                    "errorMessage": format!(
                        "Graphite does not provide dynamic tool `{tool}` to external Codex agents"
                    )
                }))
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "error": {
                    "code": -32601,
                    "message": format!("method not supported by Graphite Codex client: {method}")
                }
            }),
        }
    }

    fn decide(&self, tool: &str, arguments: &Value) -> &'static str {
        if self.cancel.is_cancelled() {
            return "cancel";
        }
        let mode = self.request.permission_mode.trim().to_ascii_lowercase();
        if matches!(mode.as_str(), "deny" | "readonly") {
            return "decline";
        }
        if mode == "yolo" {
            return "accept";
        }
        match &self.request.approval {
            Some(approval) => match approval.approve(tool, arguments) {
                Ok(true) => "accept",
                _ => {
                    if self.cancel.is_cancelled() {
                        "cancel"
                    } else {
                        "decline"
                    }
                }
            },
            None => "decline",
        }
    }

    fn handle_notification(&mut self, method: &str, params: &Value) -> AgentResult<()> {
        match method {
            "item/agentMessage/delta" => {
                if let Some(delta) = params.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.streamed_text = true;
                    self.emit(BackendEvent::TextDelta(delta.to_owned()))?;
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                if let Some(delta) = params.get("delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    self.streamed_reasoning = true;
                    self.emit(BackendEvent::ReasoningDelta(delta.to_owned()))?;
                }
            }
            "item/started" => {
                if let Some(item) = params.get("item")
                    && let Some((id, name, arguments)) = codex_tool_call_from_item(item)
                {
                    self.open_tools.insert(id.clone());
                    self.emit(BackendEvent::ToolCall {
                        id,
                        name,
                        arguments,
                    })?;
                }
            }
            "item/completed" => {
                let Some(item) = params.get("item") else {
                    return Ok(());
                };
                match item.get("type").and_then(Value::as_str).unwrap_or_default() {
                    "agentMessage" => {
                        if !self.streamed_text
                            && let Some(text) = item.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            self.emit(BackendEvent::TextDelta(text.to_owned()))?;
                        }
                    }
                    "reasoning" => {
                        if !self.streamed_reasoning
                            && let Some(text) = reasoning_text(item)
                            && !text.is_empty()
                        {
                            self.emit(BackendEvent::ReasoningDelta(text))?;
                        }
                    }
                    _ => {
                        if let Some((id, name, arguments)) = codex_tool_call_from_item(item) {
                            if !self.open_tools.remove(&id) {
                                self.emit(BackendEvent::ToolCall {
                                    id: id.clone(),
                                    name: name.clone(),
                                    arguments,
                                })?;
                            }
                            let (ok, output) = codex_tool_result(item);
                            self.emit(BackendEvent::ToolResult {
                                id,
                                name: Some(name),
                                ok,
                                output,
                            })?;
                        }
                    }
                }
            }
            "thread/tokenUsage/updated" => {
                if let Some(last) = params.pointer("/tokenUsage/last") {
                    self.usage = Some(parse_codex_usage(last));
                }
            }
            "turn/completed" => {
                if let Some(usage) = self.usage.take() {
                    self.emit(BackendEvent::Usage(usage))?;
                }
                let turn = params.get("turn");
                let status = turn
                    .and_then(|turn| turn.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                let outcome = match status {
                    "completed" => Ok(TurnEndReason::Completed),
                    "interrupted" => Err("codex turn interrupted".into()),
                    "failed" => Err(turn
                        .and_then(|turn| turn.pointer("/error/message"))
                        .and_then(Value::as_str)
                        .or(self.failure.as_deref())
                        .unwrap_or("codex turn failed")
                        .to_owned()),
                    other => Err(format!("codex turn ended with status {other}")),
                };
                self.completed = Some(outcome);
            }
            "error" => {
                let will_retry = params
                    .get("willRetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !will_retry
                    && let Some(message) = params.pointer("/error/message").and_then(Value::as_str)
                {
                    self.failure = Some(message.to_owned());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn codex_turn_input(
    text: &str,
    images: &[ModelImage],
    image_dir: &std::path::Path,
    sequence: &mut usize,
) -> AgentResult<Vec<Value>> {
    let mut input = vec![json!({ "type": "text", "text": text })];
    for image in images {
        let bytes = process::decode_base64(&image.data).ok_or_else(|| {
            AgentError::InvalidArguments("invalid base64 image attachment".into())
        })?;
        let extension = match image.mime.as_str() {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            other if other.starts_with("image/") => other
                .trim_start_matches("image/")
                .split('+')
                .next()
                .unwrap_or("png"),
            _ => "png",
        };
        *sequence += 1;
        let path = image_dir.join(format!("image-{}.{}", *sequence, extension));
        std::fs::write(&path, bytes)?;
        input.push(json!({
            "type": "localImage",
            "path": path.to_string_lossy()
        }));
    }
    Ok(input)
}

fn scalar_default(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn error_reply(request_id: Value, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "error": { "code": -32000, "message": message }
    })
}

fn elicitation_form_fields(schema: &Value) -> Vec<BackendFormField> {
    let required: std::collections::HashSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    for (id, property) in properties {
        let kind = property
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("string");
        let mut options: Vec<String> = Vec::new();
        if kind == "string" {
            if let Some(values) = property.get("enum").and_then(Value::as_array) {
                options.extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        } else if kind == "array" {
            if let Some(values) = property.pointer("/items/enum").and_then(Value::as_array) {
                options.extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        } else if kind == "boolean" {
            options.push("true".into());
            options.push("false".into());
        }
        fields.push(BackendFormField {
            id: id.clone(),
            label: property
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_owned(),
            description: property
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned),
            options,
            secret: property.get("format").and_then(Value::as_str) == Some("password"),
            required: required.contains(id.as_str()),
            default_value: property.get("default").and_then(scalar_default),
        });
    }
    fields.sort_by(|left, right| left.id.cmp(&right.id));
    fields
}

fn elicitation_content(
    schema: &Value,
    values: &std::collections::BTreeMap<String, String>,
) -> Value {
    let mut object = serde_json::Map::new();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Value::Object(object);
    };
    for (id, property) in properties {
        let Some(raw) = values.get(id) else {
            continue;
        };
        let value = match property
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("string")
        {
            "boolean" => Value::Bool(matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes" | "是"
            )),
            "integer" => raw
                .trim()
                .parse::<i64>()
                .map(|value| json!(value))
                .unwrap_or_else(|_| json!(raw)),
            "number" => raw
                .trim()
                .parse::<f64>()
                .map(|value| json!(value))
                .unwrap_or_else(|_| json!(raw)),
            "array" => {
                let items: Vec<Value> = if raw.trim().starts_with('[') {
                    serde_json::from_str::<Value>(raw)
                        .ok()
                        .and_then(|value| value.as_array().cloned())
                        .unwrap_or_default()
                } else {
                    let item_type = property
                        .pointer("/items/type")
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    raw.split([',', '\n'])
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(|item| match item_type {
                            "integer" => item
                                .parse::<i64>()
                                .map(|value| json!(value))
                                .unwrap_or_else(|_| json!(item)),
                            "number" => item
                                .parse::<f64>()
                                .map(|value| json!(value))
                                .unwrap_or_else(|_| json!(item)),
                            "boolean" => json!(matches!(
                                item.to_ascii_lowercase().as_str(),
                                "true" | "1" | "yes"
                            )),
                            _ => json!(item),
                        })
                        .collect()
                };
                Value::Array(items)
            }
            _ => json!(raw),
        };
        object.insert(id.clone(), value);
    }
    Value::Object(object)
}

fn user_input_form_fields(questions: &[Value]) -> Vec<BackendFormField> {
    questions
        .iter()
        .filter_map(|question| {
            let id = question.get("id").and_then(Value::as_str)?;
            let header = question
                .get("header")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let prompt = question
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let options = question
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(|option| {
                            option
                                .get("label")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(BackendFormField {
                id: id.to_owned(),
                label: if header.trim().is_empty() {
                    prompt.to_owned()
                } else {
                    header.to_owned()
                },
                description: (!prompt.trim().is_empty()).then(|| prompt.to_owned()),
                options,
                secret: question
                    .get("isSecret")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                required: true,
                default_value: None,
            })
        })
        .collect()
}

fn user_input_answers(
    questions: &[Value],
    values: &std::collections::BTreeMap<String, String>,
) -> Value {
    let mut answers = serde_json::Map::new();
    for question in questions {
        let Some(id) = question.get("id").and_then(Value::as_str) else {
            continue;
        };
        let value = values.get(id).cloned().unwrap_or_default();
        answers.insert(id.to_owned(), json!({ "answers": [value] }));
    }
    json!({ "answers": answers })
}

fn legacy_review_decision(decision: &str) -> Value {
    match decision {
        "accept" => json!("approved"),
        "cancel" => json!("abort"),
        _ => json!({
            "denied": { "rejection": "用户或 Graphite 审批策略拒绝了该操作" }
        }),
    }
}
