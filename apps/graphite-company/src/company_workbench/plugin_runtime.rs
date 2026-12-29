//! Company-side plugin tool runtime.
//!
//! Loads enabled plugins from `<config-root>/plugins`, exposes manifest-declared
//! standalone tools to company agents, enforces `company.plugin.use`, and
//! records every plugin tool call in the company permission audit log.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pg_agent_core::{AgentError, AgentResult, ToolDispatcher, ToolInvocation, ToolRisk, ToolSpec};
use pg_model::{PluginRegistry, PluginToolDescriptor};
use pg_plugin_host::PluginCatalog;
use serde_json::Value;

use super::permissions::{CompanyPermissions, capabilities};

pub struct PluginToolDispatcher<D> {
    inner: D,
    registry: Option<Arc<PluginRegistry>>,
    allowed: bool,
    actor: String,
    root: PathBuf,
}

impl<D: ToolDispatcher> PluginToolDispatcher<D> {
    pub fn load(inner: D, root: &Path, actor: impl Into<String>, allowed: bool) -> Self {
        let registry = load_registry(root);
        Self {
            inner,
            registry,
            allowed,
            actor: actor.into(),
            root: root.to_path_buf(),
        }
    }

    pub fn from_registry(
        inner: D,
        registry: Arc<PluginRegistry>,
        actor: impl Into<String>,
        root: impl Into<PathBuf>,
        allowed: bool,
    ) -> Self {
        Self {
            inner,
            registry: Some(registry),
            allowed,
            actor: actor.into(),
            root: root.into(),
        }
    }

    fn registered(&self, name: &str) -> Option<&PluginToolDescriptor> {
        self.registry
            .as_ref()
            .and_then(|registry| registry.plugin_tool(name))
    }

    fn descriptor(&self, name: &str) -> Option<&PluginToolDescriptor> {
        self.allowed.then(|| self.registered(name)).flatten()
    }

    fn call_plugin(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        let Some(registry) = &self.registry else {
            return Err(AgentError::UnknownTool(name.into()));
        };
        let result = registry
            .call_plugin_tool(name, arguments)
            .ok_or_else(|| AgentError::UnknownTool(name.into()))?;
        match result {
            Ok(value) => match serde_json::to_string(&value) {
                Ok(output) => {
                    self.record(name, true);
                    Ok(output)
                }
                Err(error) => {
                    self.record(name, false);
                    Err(AgentError::ToolFailed {
                        name: name.into(),
                        message: format!("serialize plugin result: {error}"),
                    })
                }
            },
            Err(error) => {
                self.record(name, false);
                Err(AgentError::ToolFailed {
                    name: name.into(),
                    message: error.reason,
                })
            }
        }
    }

    fn record(&self, name: &str, ok: bool) {
        let path = self.root.join("agent-company").join("agent_company.db");
        let Ok(mut permissions) = CompanyPermissions::open(&path) else {
            return;
        };
        let detail = if ok { "ok" } else { "error" };
        let _ = permissions.record_audit(
            &self.actor,
            name,
            "plugin.tool.call",
            Some(capabilities::PLUGIN_USE),
            Some(detail),
        );
    }
}

impl<D: ToolDispatcher> ToolDispatcher for PluginToolDispatcher<D> {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut specs = self.inner.specs();
        if self.allowed
            && let Some(registry) = &self.registry
        {
            let mut plugin_specs: Vec<ToolSpec> = registry
                .plugin_tools()
                .iter()
                .map(|tool| ToolSpec {
                    name: tool.id.clone(),
                    description: tool.description.clone(),
                    parameters: tool.parameters.clone(),
                    risk: risk_from_str(&tool.risk),
                })
                .collect();
            plugin_specs.sort_by(|left, right| left.name.cmp(&right.name));
            for spec in plugin_specs {
                if !specs.iter().any(|existing| existing.name == spec.name) {
                    specs.push(spec);
                }
            }
        }
        specs
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        if let Some(descriptor) = self.registered(name) {
            return self.allowed.then(|| risk_from_str(&descriptor.risk));
        }
        self.inner.risk(name)
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        if self.registered(name).is_some() {
            if !self.allowed {
                return Err(AgentError::ToolFailed {
                    name: name.into(),
                    message: format!(
                        "plugin tool requires capability {}",
                        capabilities::PLUGIN_USE
                    ),
                });
            }
            return self.call_plugin(name, arguments);
        }
        self.inner.execute(name, arguments)
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        if self.registered(name).is_some() {
            return self.allowed;
        }
        self.inner.allows(name, arguments)
    }

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        if self.registered(name).is_some() {
            None
        } else {
            self.inner.unavailable_reason(name)
        }
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        if self.registered(call.name).is_some() {
            if !self.allowed {
                return Err(AgentError::ToolFailed {
                    name: call.name.into(),
                    message: format!(
                        "plugin tool requires capability {}",
                        capabilities::PLUGIN_USE
                    ),
                });
            }
            if call.cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            return self.call_plugin(call.name, call.arguments);
        }
        self.inner.execute_with(call)
    }
}

fn load_registry(root: &Path) -> Option<Arc<PluginRegistry>> {
    let directory = root.join("plugins");
    if !directory.exists() {
        return None;
    }
    let catalog = PluginCatalog::new(directory);
    match catalog.build_registry(PluginRegistry::new()) {
        Ok(registry) if !registry.plugin_tools().is_empty() => Some(Arc::new(registry)),
        Ok(_) => None,
        Err(error) => {
            log::warn!(target: "company.plugin", "failed to load plugin tools: {error}");
            None
        }
    }
}

fn risk_from_str(value: &str) -> ToolRisk {
    match value {
        "read" => ToolRisk::ReadOnly,
        "write" => ToolRisk::Write,
        "network" => ToolRisk::Network,
        "shell" => ToolRisk::Shell,
        _ => ToolRisk::Unknown,
    }
}

#[cfg(test)]
#[path = "plugin_runtime_tests.rs"]
mod tests;
