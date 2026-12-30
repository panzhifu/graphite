//! App-level MCP server runtime shared by employee chat and the background
//! message worker. Reads `<config-root>/mcp.json`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use pg_agent_core::{
    AgentResult, McpConfig, McpToolBridge, ToolDispatcher, ToolInvocation, ToolPreflight, ToolRisk,
    ToolSpec,
};

use super::company_tools::CompanyRuntime;
use super::permissions::{CompanyPermissions, capabilities};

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
