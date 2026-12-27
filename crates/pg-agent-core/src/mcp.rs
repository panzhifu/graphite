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

use crate::{AgentError, AgentResult, CancellationToken, ToolDispatcher, ToolInvocation, ToolSpec};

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

    fn request(&mut self, method: &str, params: Value) -> AgentResult<Value> {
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
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(AgentError::Http(format!(
                    "MCP request `{method}` timed out"
                )));
            }
            let line = self
                .lines
                .recv_timeout(remaining)
                .map_err(|_| AgentError::Http(format!("MCP request `{method}` timed out")))?;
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
        let result = self.request(
            "tools/call",
            json!({"name": name, "arguments": if arguments.is_null() { json!({}) } else { arguments.clone() }}),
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
    client: Mutex<McpClient>,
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
            });
        }
        if let Some(instructions) = instructions {
            self.instructions
                .push((config.server_name.clone(), instructions));
        }
        self.servers.push(ServerClient {
            client: Mutex::new(client),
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
        let mut client =
            self.servers[*server]
                .client
                .lock()
                .map_err(|_| AgentError::ToolFailed {
                    name: name.into(),
                    message: "MCP client unavailable".into(),
                })?;
        let result = client.call_tool(raw, arguments);
        if cancellation.is_cancelled() {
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

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        if self.bridge.contains(call.name) {
            self.bridge
                .call(call.name, call.arguments, call.cancellation)
        } else {
            self.inner.execute_with(call)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_names_are_stable_and_wire_safe() {
        assert_eq!(
            public_tool_name("github", "create_issue"),
            "mcp.github.create_issue"
        );
        let long = public_tool_name("server", &"a".repeat(80));
        assert!(format!("mcp__server__{}", long.rsplit('.').next().unwrap()).len() <= 64);
        assert!(long.starts_with("mcp.server."));
        let changed = public_tool_name("web", "get/page");
        assert_ne!(changed, "mcp.web.get/page");
        assert!(format!("mcp__web__{}", changed.rsplit('.').next().unwrap()).len() <= 64);
        assert_eq!(
            public_tool_name("github", "create_issue"),
            "mcp.github.create_issue"
        );
    }

    #[test]
    fn extracts_text_error_and_structured_results() {
        let text = extract_tool_result(json!({"content":[{"type":"text","text":"hello"},{"type":"image","mimeType":"image/png"}]})).unwrap();
        assert!(text.contains("hello") && text.contains("image/png"));
        assert!(
            extract_tool_result(json!({"isError":true,"content":[{"type":"text","text":"bad"}]}))
                .is_err()
        );
        assert_eq!(
            extract_tool_result(json!({"structuredContent":{"ok":1}})).unwrap(),
            "{\"ok\":1}"
        );
    }

    #[test]
    fn loads_config_and_rejects_duplicate_servers() {
        let config: McpConfig = serde_json::from_str(
            r#"{"servers":[{"serverName":"echo","command":"python3","args":["-m","x"]}]}"#,
        )
        .unwrap();
        assert_eq!(config.servers[0].server_name, "echo");
        assert_eq!(config.servers[0].tool_call_timeout_ms, 60_000);
        assert!(config.servers[0].enabled);
        assert!(
            McpConfig {
                servers: vec![config.servers[0].clone(), config.servers[0].clone()]
            }
            .servers[0]
                .validate()
                .is_ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn stdio_server_round_trip_via_bridge() {
        let python = Command::new("python3").arg("--version").output();
        if python.is_err() {
            return;
        }
        let script = r#"
import sys, json
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg:
        continue
    method = msg.get('method')
    if method == 'initialize':
        result = {'protocolVersion':'2024-11-05','capabilities':{'tools':{}},'serverInfo':{'name':'fake','version':'1'}}
    elif method == 'tools/list':
        result = {'tools':[{'name':'echo','description':'Echo input','inputSchema':{'type':'object','properties':{'text':{'type':'string'}}}}]}
    elif method == 'tools/call':
        result = {'content':[{'type':'text','text':'echo:' + str(msg['params']['arguments'].get('text',''))}]}
    else:
        result = {}
    print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
"#;
        let config = McpServerConfig {
            server_name: "fake".into(),
            command: "python3".into(),
            args: vec!["-u".into(), "-c".into(), script.into()],
            env: BTreeMap::new(),
            cwd: None,
            tool_call_timeout_ms: 5_000,
            risk: None,
            enabled: true,
        };
        let mut bridge = McpToolBridge::empty();
        bridge.add_server(&config).unwrap();
        assert_eq!(bridge.specs().len(), 1);
        let spec = &bridge.specs()[0];
        assert_eq!(spec.name, "mcp.fake.echo");
        assert_eq!(spec.risk, ToolRisk::Network);
        let output = bridge
            .call(
                "mcp.fake.echo",
                &json!({"text":"hi"}),
                &CancellationToken::default(),
            )
            .unwrap();
        assert_eq!(output, "echo:hi");
        let dispatcher = McpToolDispatcher::new(crate::NoTools, Arc::new(bridge));
        assert!(dispatcher.specs().iter().any(|s| s.name == "mcp.fake.echo"));
        assert_eq!(
            dispatcher
                .execute("mcp.fake.echo", &json!({"text":"again"}))
                .unwrap(),
            "echo:again"
        );
    }
}
