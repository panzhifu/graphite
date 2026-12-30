//! Company-side plugin tools registered into the unified tool registry.
//!
//! Manifest-declared standalone tools carry the same exposure/category/keyword
//! metadata as native company tools, so they share `tool_search`, capability
//! gating (`company.plugin.use`) and audit (`plugin.tool.call`).

use std::path::Path;
use std::sync::Arc;

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_model::{PluginRegistry, PluginToolDescriptor};
use pg_plugin_host::PluginCatalog;
use pg_tool_api::{
    ToolCapabilities, ToolCapability, ToolConcurrency, ToolExposure, ToolMeta, ToolOutput,
    ToolOutputSpec, ToolScope,
};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct PluginArgs(Map<String, Value>);

#[derive(Clone)]
pub struct PluginTool {
    registry: Arc<PluginRegistry>,
    descriptor: PluginToolDescriptor,
}

impl PluginTool {
    pub fn all(registry: Arc<PluginRegistry>) -> Vec<Self> {
        let mut descriptors = registry.plugin_tools().to_vec();
        descriptors.sort_by(|left, right| left.id.cmp(&right.id));
        descriptors
            .into_iter()
            .map(|descriptor| Self {
                registry: registry.clone(),
                descriptor,
            })
            .collect()
    }

    pub fn descriptor(&self) -> &PluginToolDescriptor {
        &self.descriptor
    }

    fn record(&self, ctx: &mut CompanyPermissionContext, detail: &str) {
        let _ = ctx.permissions.record_audit(
            &ctx.actor,
            &self.descriptor.id,
            "plugin.tool.call",
            Some(capabilities::PLUGIN_USE),
            Some(detail),
        );
    }
}

impl Tool<CompanyPermissionContext> for PluginTool {
    type Args = PluginArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        &self.descriptor.id
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.descriptor.description.clone()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.descriptor.parameters.clone()
    }

    fn risk(&self) -> ToolRisk {
        risk_from_str(&self.descriptor.risk)
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::PLUGIN_USE).ok()
    }

    fn meta(&self) -> ToolMeta {
        meta_from_descriptor(&self.descriptor)
    }

    fn capabilities(&self) -> ToolCapabilities {
        let risk = self.risk();
        let concurrency = match self.descriptor.concurrency.as_str() {
            "parallel_safe" => ToolConcurrency::ParallelSafe,
            _ => ToolConcurrency::Sequential,
        };
        let timeout_ms = self.descriptor.timeout_ms.or_else(|| {
            (self.descriptor.risk == "network" || self.descriptor.risk == "shell").then_some(60_000)
        });
        let scope = if risk == ToolRisk::ReadOnly {
            ToolScope::Read
        } else {
            ToolScope::Write
        };
        ToolCapabilities {
            read_only: risk == ToolRisk::ReadOnly,
            destructive: risk == ToolRisk::Destructive,
            scope,
            concurrency,
            timeout_ms,
            supports_cancel: true,
            streaming: false,
        }
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        PluginArgs(arguments): PluginArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let arguments = Value::Object(arguments);
        let result = self
            .registry
            .call_plugin_tool(&self.descriptor.id, &arguments)
            .ok_or_else(|| AgentError::UnknownTool(self.descriptor.id.clone()))?;
        match result {
            Ok(value) => {
                self.record(ctx, "ok");
                Ok(ToolOutput::json(value))
            }
            Err(error) => {
                self.record(ctx, "error");
                Err(AgentError::ToolFailed {
                    name: self.descriptor.id.clone(),
                    message: error.reason,
                })
            }
        }
    }
}

pub(crate) fn load_registry(root: &Path) -> Option<Arc<PluginRegistry>> {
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

pub(crate) fn meta_from_descriptor(descriptor: &PluginToolDescriptor) -> ToolMeta {
    let exposure = match descriptor.exposure.as_str() {
        "direct" => ToolExposure::Direct,
        _ => ToolExposure::Deferred,
    };
    let category = if descriptor.category.trim().is_empty() {
        "plugin".to_owned()
    } else {
        descriptor.category.trim().to_owned()
    };
    let mut keywords = descriptor.keywords.clone();
    if !descriptor.label.trim().is_empty() && !keywords.contains(&descriptor.label) {
        keywords.push(descriptor.label.clone());
    }
    if !keywords
        .iter()
        .any(|keyword| keyword == &descriptor.plugin_id)
    {
        keywords.push(descriptor.plugin_id.clone());
    }
    for keyword in ["plugin", "插件"] {
        if !keywords.iter().any(|existing| existing == keyword) {
            keywords.push(keyword.to_owned());
        }
    }
    let mut meta = ToolMeta {
        exposure,
        category,
        keywords,
        guidance: descriptor.guidance.clone(),
    };
    if meta.guidance.is_none() {
        meta.guidance = Some(format!(
            "插件工具：{}（{}）",
            descriptor.label.trim(),
            descriptor.plugin_id
        ));
    }
    meta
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
