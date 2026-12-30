//! MCP (Model Context Protocol) stdio client and tool bridge.
//!
//! Follows DeepSeek Harness's model: one configured server exposes tools under
//! stable server-qualified public names (`mcp.<server>.<tool>` locally, encoded
//! to `mcp__<server>__<tool>` on the model wire), while raw names are only sent
//! back to the server. MCP tools default to `ToolRisk::Network` so hosts can
//! require approval or filter them.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use pg_tool_api::ToolRisk;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    AgentError, AgentResult, CancellationToken, ToolDispatcher, ToolInvocation, ToolPreflight,
    ToolSpec,
};

const PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_PAGES: usize = 20;
const MAX_WIRE_NAME: usize = 64;

fn default_timeout_ms() -> u64 {
    60_000
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    #[serde(rename = "serverName", alias = "server_name")]
    pub server_name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub tool_call_timeout_ms: u64,
    #[serde(default)]
    pub risk: Option<ToolRisk>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl McpServerConfig {
    pub fn validate(&self) -> AgentResult<()> {
        let valid = !self.server_name.is_empty()
            && self.server_name.len() <= 24
            && self
                .server_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        if !valid {
            return Err(AgentError::InvalidArguments(
                "MCP serverName must match [A-Za-z0-9_-]{1,24}".into(),
            ));
        }
        if self.command.trim().is_empty() {
            return Err(AgentError::InvalidArguments(
                "MCP command must not be empty".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    #[serde(default)]
    pub servers: Vec<McpServerConfig>,
}

impl McpConfig {
    pub fn from_path(path: &Path) -> AgentResult<Self> {
        let text = std::fs::read_to_string(path)?;
        let config: Self = serde_json::from_str(&text)?;
        let mut names = HashSet::new();
        for server in &config.servers {
            server.validate()?;
            if !names.insert(server.server_name.clone()) {
                return Err(AgentError::InvalidArguments(format!(
                    "duplicate MCP serverName: {}",
                    server.server_name
                )));
            }
        }
        Ok(config)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpRemoteTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

pub struct McpClient {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
    timeout: Duration,
    pub server_info: Option<Value>,
    pub instructions: Option<String>,
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn scrubbed_command(config: &McpServerConfig) -> Command {
    let mut command = Command::new(&config.command);
    command.args(&config.args);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if let Some(cwd) = &config.cwd {
        command.current_dir(cwd);
    }
    for (key, _) in std::env::vars() {
        let upper = key.to_ascii_uppercase();
        if upper.contains("KEY")
            || upper.contains("PASSWORD")
            || upper.contains("SECRET")
            || upper.contains("TOKEN")
            || upper.starts_with("DSH_")
        {
            command.env_remove(&key);
        }
    }
    for (key, value) in &config.env {
        command.env(key, value);
    }
    command
}

impl McpClient {
    pub fn connect(config: &McpServerConfig) -> AgentResult<Self> {
        config.validate()?;
        let mut command = scrubbed_command(config);
        let mut child = command.spawn().map_err(|error| AgentError::ToolFailed {
            name: format!("mcp.{}", config.server_name),
            message: format!("failed to start MCP server: {error}"),
        })?;
        let stdin = child.stdin.take().ok_or_else(|| AgentError::ToolFailed {
            name: format!("mcp.{}", config.server_name),
            message: "MCP server stdin unavailable".into(),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| AgentError::ToolFailed {
            name: format!("mcp.{}", config.server_name),
            message: "MCP server stdout unavailable".into(),
        })?;
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name(format!("mcp-reader-{}", config.server_name))
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(line) => {
                            if tx.send(line).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        let mut client = Self {
            child,
            stdin,
            lines: rx,
            next_id: 1,
            timeout: Duration::from_millis(config.tool_call_timeout_ms.max(1)),
            server_info: None,
            instructions: None,
        };
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "graphite", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        client.server_info = initialized.get("serverInfo").cloned();
        client.instructions = initialized
            .get("instructions")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        client.notify("notifications/initialized", json!({}))?;
        Ok(client)
    }

    fn send(&mut self, message: &Value) -> AgentResult<()> {
        let line = serde_json::to_string(message)?;
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;
        Ok(())
    }

    fn notify(&mut self, method: &str, params: Value) -> AgentResult<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn is_disconnected(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)) | Err(_))
    }

    fn request(&mut self, method: &str, params: Value) -> AgentResult<Value> {
        self.request_with_cancel(method, params, None)
    }

    fn request_with_cancel(
        &mut self,
        method: &str,
        params: Value,
        cancel: Option<&CancellationToken>,
    ) -> AgentResult<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        let deadline = std::time::Instant::now() + self.timeout;
        loop {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(AgentError::Cancelled);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(AgentError::Http(format!(
                    "MCP request `{method}` timed out"
                )));
            }
            let wait = if cancel.is_some() {
                remaining.min(Duration::from_millis(50))
            } else {
                remaining
            };
            let line = match self.lines.recv_timeout(wait) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Timeout) if cancel.is_some() => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(AgentError::Http(format!(
                        "MCP request `{method}` timed out"
                    )));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(AgentError::Io(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        format!("MCP server disconnected during `{method}`"),
                    )));
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("MCP server returned an error");
                return Err(AgentError::ToolFailed {
                    name: "mcp".into(),
                    message: message.to_owned(),
                });
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    pub fn list_tools(&mut self) -> AgentResult<Vec<McpRemoteTool>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let result = self.request(
                "tools/list",
                cursor
                    .as_ref()
                    .map(|cursor| json!({"cursor": cursor}))
                    .unwrap_or_else(|| json!({})),
            )?;
            let Some(items) = result.get("tools").and_then(Value::as_array) else {
                return Err(AgentError::InvalidEvent(
                    "MCP tools/list result has no tools array".into(),
                ));
            };
            let mut seen = HashSet::new();
            for item in items {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| AgentError::InvalidEvent("MCP tool has no name".into()))?;
                if !seen.insert(name.to_owned()) {
                    return Err(AgentError::InvalidEvent(format!(
                        "MCP server listed duplicate tool `{name}`"
                    )));
                }
                tools.push(McpRemoteTool {
                    name: name.to_owned(),
                    description: item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    input_schema: item
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type":"object"})),
                });
            }
            let next = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if next.is_none() || next == cursor {
                break;
            }
            cursor = next;
        }
        Ok(tools)
    }

    pub fn call_tool(&mut self, name: &str, arguments: &Value) -> AgentResult<String> {
        self.call_tool_with_cancel(name, arguments, &CancellationToken::default())
    }

    pub fn call_tool_with_cancel(
        &mut self,
        name: &str,
        arguments: &Value,
        cancel: &CancellationToken,
    ) -> AgentResult<String> {
        let result = self.request_with_cancel(
            "tools/call",
            json!({"name": name, "arguments": if arguments.is_null() { json!({}) } else { arguments.clone() }}),
            Some(cancel),
        )?;
        extract_tool_result(result)
    }
}

pub(crate) fn extract_tool_result(result: Value) -> AgentResult<String> {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut parts = Vec::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for item in content {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parts.push(text.to_owned());
                    }
                }
                Some("image") => {
                    let mime = item
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("image");
                    parts.push(format!("[MCP image: {mime}]"));
                }
                Some("resource") => {
                    let resource = item.get("resource");
                    if let Some(text) = resource
                        .and_then(|resource| resource.get("text"))
                        .and_then(Value::as_str)
                    {
                        parts.push(text.to_owned());
                    } else {
                        let uri = resource
                            .and_then(|resource| resource.get("uri"))
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        parts.push(format!("[MCP resource: {uri}]"));
                    }
                }
                Some("resource_link") => {
                    let uri = item.get("uri").and_then(Value::as_str).unwrap_or("unknown");
                    parts.push(format!("[MCP resource: {uri}]"));
                }
                _ => {}
            }
        }
    }
    if parts.is_empty()
        && let Some(structured) = result.get("structuredContent")
    {
        parts.push(serde_json::to_string(structured)?);
    }
    let text = parts.join("\n");
    if is_error {
        return Err(AgentError::ToolFailed {
            name: "mcp".into(),
            message: if text.trim().is_empty() {
                "MCP tool returned isError".into()
            } else {
                text
            },
        });
    }
    Ok(text)
}

fn fnv64(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn public_tool_name(server: &str, raw: &str) -> String {
    let clean = |value: &str| -> String {
        value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
                    ch
                } else {
                    '_'
                }
            })
            .collect()
    };
    let server = clean(server);
    let mut raw_clean = clean(raw);
    if raw_clean.is_empty() {
        raw_clean = "tool".into();
    }
    let unchanged = raw_clean == raw;
    let server_wire = server.len();
    let raw_limit = MAX_WIRE_NAME.saturating_sub(5 + server_wire + 2 + 10);
    let mut name = format!("mcp.{server}.{raw_clean}");
    let wire_len = format!("mcp__{server}__{raw_clean}").len();
    if !unchanged || wire_len > MAX_WIRE_NAME || raw_limit < 1 {
        let hash = format!("{:08x}", fnv64(&format!("{server}\0{raw}")) & 0xffff_ffff);
        if raw_clean.len() > raw_limit.max(1) {
            raw_clean.truncate(raw_clean.floor_char_boundary(raw_limit.max(1)));
        }
        name = format!("mcp.{server}.{raw_clean}_{hash}");
    }
    name
}

struct ServerClient {
    client: Mutex<Option<McpClient>>,
    config: McpServerConfig,
}

pub struct McpToolBridge {
    servers: Vec<ServerClient>,
    routes: HashMap<String, (usize, String, ToolRisk)>,
    specs: Vec<ToolSpec>,
    instructions: Vec<(String, String)>,
}

impl McpToolBridge {
    pub fn empty() -> Self {
        Self {
            servers: Vec::new(),
            routes: HashMap::new(),
            specs: Vec::new(),
            instructions: Vec::new(),
        }
    }

    pub fn connect(configs: &[McpServerConfig]) -> Self {
        let mut bridge = Self::empty();
        for config in configs {
            if !config.enabled {
                continue;
            }
            if let Err(error) = bridge.add_server(config) {
                log::warn!(target: "agent.mcp", "MCP server {} failed to connect: {error}", config.server_name);
            }
        }
        bridge
    }

    pub fn add_server(&mut self, config: &McpServerConfig) -> AgentResult<()> {
        let mut client = McpClient::connect(config)?;
        let tools = client.list_tools()?;
        let instructions = client.instructions.clone();
        let risk = config.risk.unwrap_or(ToolRisk::Network);
        let server_index = self.servers.len();
        let mut new_routes = Vec::new();
        let mut new_specs = Vec::new();
        let mut names = HashSet::new();
        for tool in tools {
            let public = public_tool_name(&config.server_name, &tool.name);
            if !names.insert(public.clone()) || self.routes.contains_key(&public) {
                return Err(AgentError::InvalidArguments(format!(
                    "MCP tool name collision: {public}"
                )));
            }
            new_routes.push((public.clone(), (server_index, tool.name, risk)));
            new_specs.push(ToolSpec {
                name: public,
                description: if tool.description.trim().is_empty() {
                    format!("MCP tool from {}", config.server_name)
                } else {
                    tool.description
                },
                parameters: tool.input_schema,
                risk,
                ..Default::default()
            });
        }
        if let Some(instructions) = instructions {
            self.instructions
                .push((config.server_name.clone(), instructions));
        }
        self.servers.push(ServerClient {
            client: Mutex::new(Some(client)),
            config: config.clone(),
        });
        for (name, route) in new_routes {
            self.routes.insert(name, route);
        }
        self.specs.extend(new_specs);
        Ok(())
    }

    pub fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.routes.get(name).map(|(_, _, risk)| *risk)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.routes.contains_key(name)
    }

    pub fn instructions(&self) -> String {
        self.instructions
            .iter()
            .map(|(server, text)| format!("[MCP server {server}]\n{text}"))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Instructions advertised by one MCP server, if any.
    pub fn instructions_for(&self, server: &str) -> Option<&str> {
        self.instructions
            .iter()
            .find(|(name, _)| name == server)
            .map(|(_, text)| text.as_str())
    }

    pub fn call(
        &self,
        name: &str,
        arguments: &Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<String> {
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let (server, raw, _) = self
            .routes
            .get(name)
            .ok_or_else(|| AgentError::UnknownTool(name.into()))?;
        let server_client = &self.servers[*server];
        let mut slot = server_client
            .client
            .lock()
            .map_err(|_| AgentError::ToolFailed {
                name: name.into(),
                message: "MCP client unavailable".into(),
            })?;
        let disconnected = match slot.as_mut() {
            Some(client) => client.is_disconnected(),
            None => true,
        };
        if disconnected {
            log::info!(
                target: "agent.mcp",
                "reconnecting MCP server {}",
                server_client.config.server_name
            );
            *slot = Some(McpClient::connect(&server_client.config)?);
        }
        let client = slot.as_mut().expect("connected above");
        let result = client.call_tool_with_cancel(raw, arguments, cancellation);
        if matches!(result, Err(AgentError::Cancelled)) || cancellation.is_cancelled() {
            *slot = None;
            return Err(AgentError::Cancelled);
        }
        result
    }
}

/// Tool dispatcher that exposes MCP server tools alongside a host dispatcher.
pub struct McpToolDispatcher<D> {
    inner: D,
    bridge: Arc<McpToolBridge>,
}

impl<D> McpToolDispatcher<D> {
    pub fn new(inner: D, bridge: Arc<McpToolBridge>) -> Self {
        Self { inner, bridge }
    }
}

impl<D: ToolDispatcher> ToolDispatcher for McpToolDispatcher<D> {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut specs = self.inner.specs();
        specs.extend_from_slice(self.bridge.specs());
        specs
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.inner.risk(name).or_else(|| self.bridge.risk(name))
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        if self.bridge.contains(name) {
            self.bridge
                .call(name, arguments, &CancellationToken::default())
        } else {
            self.inner.execute(name, arguments)
        }
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        self.bridge.contains(name) || self.inner.allows(name, arguments)
    }

    fn preflight(&self, call: &ToolInvocation<'_>) -> ToolPreflight {
        self.inner.preflight(call)
    }

    fn postflight(
        &self,
        call: &ToolInvocation<'_>,
        output: AgentResult<String>,
    ) -> AgentResult<String> {
        self.inner.postflight(call, output)
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        if self.bridge.contains(call.name) {
            self.bridge
                .call(call.name, call.arguments, call.cancellation)
        } else {
            self.inner.execute_with(call)
        }
    }

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        if self.bridge.contains(name) {
            None
        } else {
            self.inner.unavailable_reason(name)
        }
    }

    fn drain_loaded_tools(&self) -> Vec<String> {
        self.inner.drain_loaded_tools()
    }
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
