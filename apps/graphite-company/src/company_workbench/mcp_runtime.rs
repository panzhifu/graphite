//! App-level MCP server runtime shared by employee chat and the background
//! message worker. Reads `<config-root>/mcp.json`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use pg_agent_core::{
    AgentError, AgentResult, McpConfig, McpToolBridge, ToolDispatcher, ToolInvocation,
    ToolPreflight, ToolRisk, ToolSpec,
};
use pg_tool_api::{
    ToolCapabilities, ToolCapability, ToolConcurrency, ToolExposure, ToolMeta, ToolOutput,
    ToolOutputSpec, ToolScope,
};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::company_tools::CompanyRuntime;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::{CompanyPermissions, capabilities};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub(crate) struct McpArgs(Map<String, Value>);

/// A bridge tool registered in the unified company registry as a deferred tool.
pub(crate) struct McpTool {
    bridge: Arc<McpToolBridge>,
    spec: ToolSpec,
    server: String,
}

impl McpTool {
    pub(crate) fn new(bridge: Arc<McpToolBridge>, spec: ToolSpec) -> Self {
        let server = mcp_server_name(&spec.name);
        Self {
            bridge,
            spec,
            server,
        }
    }
}

fn mcp_server_name(name: &str) -> String {
    name.strip_prefix("mcp.")
        .and_then(|rest| rest.split_once('.'))
        .map(|(server, _)| server.to_owned())
        .unwrap_or_else(|| "mcp".to_owned())
}

impl Tool<CompanyPermissionContext> for McpTool {
    type Args = McpArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        &self.spec.name
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.spec.description.clone()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.spec.parameters.clone()
    }

    fn risk(&self) -> ToolRisk {
        self.spec.risk
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::MCP_USE).ok()
    }

    fn meta(&self) -> ToolMeta {
        let mut guidance = format!(
            "MCP 工具来自服务器 {}；可用 tool_search 按服务器名或工具名搜索；调用会写入 mcp.tool.call 审计。",
            self.server
        );
        if let Some(instructions) = self.bridge.instructions_for(&self.server)
            && !instructions.trim().is_empty()
        {
            guidance.push('\n');
            guidance.push_str(instructions.trim());
        }
        ToolMeta {
            exposure: ToolExposure::Deferred,
            category: "mcp".into(),
            keywords: vec!["mcp".into(), self.server.clone()],
            guidance: Some(guidance),
        }
    }

    fn capabilities(&self) -> ToolCapabilities {
        let risk = self.risk();
        let mut capabilities = ToolCapabilities::from_risk(risk);
        capabilities.concurrency = ToolConcurrency::Sequential;
        capabilities.timeout_ms = Some(60_000);
        capabilities.supports_cancel = true;
        capabilities.scope = if risk == ToolRisk::ReadOnly {
            ToolScope::Read
        } else {
            ToolScope::Write
        };
        capabilities
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec::default()
    }

    fn execute(
        &self,
        _ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        McpArgs(arguments): McpArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let output = self.bridge.call(
            &self.spec.name,
            &Value::Object(arguments),
            call.cancellation,
        )?;
        Ok(ToolOutput::Text(output))
    }
}

#[derive(Clone)]
pub struct McpRuntime {
    bridge: Arc<Mutex<Arc<McpToolBridge>>>,
}

impl Default for McpRuntime {
    fn default() -> Self {
        Self {
            bridge: Arc::new(Mutex::new(Arc::new(McpToolBridge::empty()))),
        }
    }
}

impl McpRuntime {
    pub fn load_root(&self, root: &Path) {
        let path = root.join("mcp.json");
        let bridge = if !path.exists() {
            Arc::new(McpToolBridge::empty())
        } else {
            match McpConfig::from_path(&path) {
                Ok(config) => {
                    log::info!(
                        target: "agent.mcp",
                        "loading {} MCP server(s) from {}",
                        config.servers.len(),
                        path.display()
                    );
                    Arc::new(McpToolBridge::connect(&config.servers))
                }
                Err(error) => {
                    log::warn!(
                        target: "agent.mcp",
                        "failed to load MCP config {}: {error}",
                        path.display()
                    );
                    Arc::new(McpToolBridge::empty())
                }
            }
        };
        *self
            .bridge
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = bridge;
    }

    pub fn current(&self) -> Arc<McpToolBridge> {
        self.bridge
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// MCP tools are gated by the company capability `company.mcp.use`
    /// (granted to L3 by default). Employees without it receive an empty bridge
    /// and no server instructions.
    pub fn bridge_for_runtime(&self, runtime: &CompanyRuntime) -> Arc<McpToolBridge> {
        if runtime.has_capability(capabilities::MCP_USE) {
            self.current()
        } else {
            Arc::new(McpToolBridge::empty())
        }
    }

    pub fn watch_root(&self, root: PathBuf) {
        let runtime = self.clone();
        let _ = std::thread::Builder::new()
            .name("mcp-config-watch".into())
            .spawn(move || {
                let path = root.join("mcp.json");
                let modified = |path: &Path| -> Option<SystemTime> {
                    std::fs::metadata(path)
                        .ok()
                        .and_then(|meta| meta.modified().ok())
                };
                let mut last = modified(&path);
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let current = modified(&path);
                    if current != last {
                        last = current;
                        log::info!(target: "agent.mcp", "mcp.json changed; reloading MCP servers");
                        runtime.load_root(&root);
                    }
                }
            });
    }
}

/// Dispatcher wrapper that records every MCP tool call in the company
/// permission audit log, including rejected/failed calls.
pub struct AuditMcpDispatcher<D> {
    inner: D,
    actor: String,
    root: PathBuf,
}

impl<D: ToolDispatcher> AuditMcpDispatcher<D> {
    pub fn new(inner: D, actor: impl Into<String>, root: impl Into<PathBuf>) -> Self {
        Self {
            inner,
            actor: actor.into(),
            root: root.into(),
        }
    }

    fn record(&self, name: &str, result: &AgentResult<String>) {
        let path = self.root.join("agent-company").join("agent_company.db");
        let Ok(mut permissions) = CompanyPermissions::open(&path) else {
            return;
        };
        let detail = if result.is_ok() { "ok" } else { "error" };
        let _ = permissions.record_audit(
            &self.actor,
            name,
            "mcp.tool.call",
            Some(capabilities::MCP_USE),
            Some(detail),
        );
    }
}

impl<D: ToolDispatcher> ToolDispatcher for AuditMcpDispatcher<D> {
    fn specs(&self) -> Vec<ToolSpec> {
        self.inner.specs()
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.inner.risk(name)
    }

    fn execute(&self, name: &str, arguments: &serde_json::Value) -> AgentResult<String> {
        let result = self.inner.execute(name, arguments);
        if name.starts_with("mcp.") {
            self.record(name, &result);
        }
        result
    }

    fn allows(&self, name: &str, arguments: &serde_json::Value) -> bool {
        self.inner.allows(name, arguments)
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
        let result = self.inner.execute_with(call);
        if call.name.starts_with("mcp.") {
            self.record(call.name, &result);
        }
        result
    }

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        self.inner.unavailable_reason(name)
    }

    fn drain_loaded_tools(&self) -> Vec<String> {
        self.inner.drain_loaded_tools()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_yields_empty_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = McpRuntime::default();
        runtime.load_root(dir.path());
        assert!(runtime.current().specs().is_empty());
    }

    #[test]
    fn audit_dispatcher_records_mcp_calls() {
        struct Echo;
        impl ToolDispatcher for Echo {
            fn specs(&self) -> Vec<ToolSpec> {
                Vec::new()
            }
            fn risk(&self, name: &str) -> Option<ToolRisk> {
                name.starts_with("mcp.").then_some(ToolRisk::Network)
            }
            fn execute(&self, _: &str, _: &serde_json::Value) -> AgentResult<String> {
                Ok("ok".into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let db_dir = dir.path().join("agent-company");
        std::fs::create_dir_all(&db_dir).unwrap();
        let db = db_dir.join("agent_company.db");
        let mut permissions = CompanyPermissions::open(&db).unwrap();
        permissions
            .set_employee_level("operator", "GH-0001", 3)
            .unwrap();
        drop(permissions);
        let dispatcher = AuditMcpDispatcher::new(Echo, "GH-0001", dir.path());
        assert_eq!(
            dispatcher
                .execute("mcp.fake.echo", &serde_json::json!({}))
                .unwrap(),
            "ok"
        );
        let permissions = CompanyPermissions::open(&db).unwrap();
        let audit = permissions.audit(10).unwrap();
        assert!(
            audit
                .iter()
                .any(|entry| entry.action == "mcp.tool.call" && entry.target == "mcp.fake.echo")
        );
    }

    #[test]
    fn mcp_tools_register_deferred_and_are_searchable() {
        use crate::company_workbench::company_tools::{CompanyProfile, CompanyToolRegistry};
        use crate::company_workbench::permission_policy::{OrganizationPolicy, PermissionAccess};
        use crate::company_workbench::permission_tool::CompanyPermissionContext;
        use pg_model::PluginRegistry;
        use serde_json::json;

        let Some(bridge) = fake_bridge() else {
            return;
        };
        let registry = Arc::new(CompanyToolRegistry::with_plugin_registry_and_mcp(
            Arc::new(PluginRegistry::new()),
            bridge,
        ));
        let access = PermissionAccess::operator();
        assert!(
            !registry
                .discover(CompanyProfile::Boss, &access)
                .iter()
                .any(|spec| spec.name == "mcp.fake.echo"),
            "MCP tool must start deferred"
        );
        let dispatcher = registry.dispatcher(
            CompanyProfile::Boss,
            access.clone(),
            CompanyPermissionContext {
                actor: "GH-0001".into(),
                permissions: CompanyPermissions::in_memory().unwrap(),
                org: OrganizationPolicy::new(),
                workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
                message_depth: 0,
                session_events: None,
            },
        );
        assert!(
            !dispatcher
                .specs()
                .iter()
                .any(|spec| spec.name == "mcp.fake.echo")
        );
        let search = dispatcher
            .execute("tool_search", &json!({"query": "mcp__fake__echo"}))
            .unwrap();
        assert!(search.contains("mcp.fake.echo"), "{search}");
        assert!(
            dispatcher
                .specs()
                .iter()
                .any(|spec| spec.name == "mcp.fake.echo")
        );
        assert_eq!(
            dispatcher
                .execute("mcp.fake.echo", &json!({"text": "hi"}))
                .unwrap(),
            "echo:hi"
        );
        assert_eq!(
            dispatcher.drain_loaded_tools(),
            vec!["mcp.fake.echo".to_owned()]
        );
        let invoice_search = registry.dispatcher(
            CompanyProfile::Boss,
            access.clone(),
            CompanyPermissionContext {
                actor: "GH-0001".into(),
                permissions: CompanyPermissions::in_memory().unwrap(),
                org: OrganizationPolicy::new(),
                workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
                message_depth: 0,
                session_events: None,
            },
        );
        let found = invoice_search
            .execute("tool_search", &json!({"query": "invoice reconciliation"}))
            .unwrap();
        assert!(found.contains("mcp.fake.echo"), "{found}");
        let denied = PermissionAccess {
            principal: "GH-0001".into(),
            is_operator: false,
            capabilities: Default::default(),
        };
        assert!(
            !registry
                .resolve(CompanyProfile::Employee, &denied)
                .specs()
                .iter()
                .any(|spec| spec.name == "mcp.fake.echo")
        );
    }

    fn fake_bridge() -> Option<Arc<McpToolBridge>> {
        let python = ["python", "python3"].into_iter().find(|command| {
            std::process::Command::new(command)
                .arg("--version")
                .output()
                .is_ok_and(|output| output.status.success())
        })?;
        let script = r#"
import sys, json
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg:
        continue
    method = msg.get('method')
    if method == 'initialize':
        result = {'protocolVersion':'2024-11-05','capabilities':{'tools':{}},'serverInfo':{'name':'fake','version':'1'},'instructions':'Fake server handles invoices and ledger reconciliation'}
    elif method == 'tools/list':
        result = {'tools':[{'name':'echo','description':'Echo input','inputSchema':{'type':'object','properties':{'text':{'type':'string','description':'Text to echo'}}}}]}
    elif method == 'tools/call':
        result = {'content':[{'type':'text','text':'echo:' + str(msg['params']['arguments'].get('text',''))}]}
    else:
        result = {}
    print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
"#;
        let config = pg_agent_core::McpServerConfig {
            server_name: "fake".into(),
            command: python.into(),
            args: vec!["-u".into(), "-c".into(), script.into()],
            env: Default::default(),
            cwd: None,
            tool_call_timeout_ms: 5_000,
            risk: None,
            enabled: true,
        };
        let bridge = McpToolBridge::connect(&[config]);
        (!bridge.specs().is_empty()).then(|| Arc::new(bridge))
    }

    #[test]
    fn mcp_tool_meta_is_deferred_and_server_scoped() {
        let bridge = Arc::new(McpToolBridge::empty());
        let spec = ToolSpec {
            name: "mcp.github.list_issues".into(),
            description: "List issues".into(),
            parameters: serde_json::json!({"type":"object"}),
            risk: ToolRisk::Network,
            ..Default::default()
        };
        let tool = McpTool::new(bridge, spec);
        let meta = tool.meta();
        assert_eq!(meta.exposure, ToolExposure::Deferred);
        assert_eq!(meta.category, "mcp");
        assert!(meta.keywords.iter().any(|keyword| keyword == "github"));
        assert!(
            meta.guidance
                .as_deref()
                .is_some_and(|text| text.contains("github"))
        );
    }

    #[test]
    fn mcp_bridge_requires_company_mcp_use_capability() {
        let dir = tempfile::tempdir().unwrap();
        let boss = CompanyRuntime::open_at(dir.path(), "GH-0000").unwrap();
        let employee = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
        let runtime = McpRuntime::default();
        assert!(Arc::ptr_eq(
            &runtime.current(),
            &runtime.bridge_for_runtime(&boss)
        ));
        assert!(!Arc::ptr_eq(
            &runtime.current(),
            &runtime.bridge_for_runtime(&employee)
        ));
    }
}
