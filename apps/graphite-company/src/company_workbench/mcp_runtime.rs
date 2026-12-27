//! App-level MCP server runtime shared by employee chat and the background
//! message worker. Reads `<config-root>/mcp.json`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use pg_agent_core::{McpConfig, McpToolBridge};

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
}
