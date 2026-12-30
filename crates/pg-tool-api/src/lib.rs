//! Shared tool contracts.

mod contracts;
mod operation;
pub use contracts::{
    InvalidToolCapability, ToolCapability, ToolContent, ToolDecision, ToolErrorInfo, ToolFailure,
    ToolGuardDenial, ToolOutputSpec,
};
pub use operation::{
    Decision, OperationError, OperationKind, OperationOutcome, OperationPhase, OperationRequest,
    OperationStatus, Receipt, ToolMetadata,
};

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Risk class used by the permission policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRisk {
    #[default]
    ReadOnly,
    Write,
    Destructive,
    Shell,
    Network,
    Unknown,
}

/// How a tool becomes visible to a model.
///
/// There is deliberately no hidden or debug-only mode: tools that a profile
/// and capability permit are either declared directly or discoverable through
/// `tool_search`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolExposure {
    #[default]
    Direct,
    Deferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolConcurrency {
    #[default]
    Sequential,
    ParallelSafe,
}

/// Multi-agent write coordination scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolScope {
    /// Tool does not mutate external state.
    #[default]
    Read,
    /// Tool mutates external state.
    Write,
}

/// Host execution capabilities declared by a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolCapabilities {
    pub read_only: bool,
    pub destructive: bool,
    pub scope: ToolScope,
    pub concurrency: ToolConcurrency,
    pub timeout_ms: Option<u64>,
    pub supports_cancel: bool,
    pub streaming: bool,
}

impl Default for ToolCapabilities {
    fn default() -> Self {
        Self {
            read_only: false,
            destructive: false,
            scope: ToolScope::Write,
            concurrency: ToolConcurrency::Sequential,
            timeout_ms: None,
            supports_cancel: false,
            streaming: false,
        }
    }
}

impl ToolCapabilities {
    pub fn from_risk(risk: ToolRisk) -> Self {
        let read_only = risk == ToolRisk::ReadOnly;
        Self {
            read_only,
            destructive: risk == ToolRisk::Destructive,
            scope: if read_only {
                ToolScope::Read
            } else {
                ToolScope::Write
            },
            ..Self::default()
        }
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    pub fn with_concurrency(mut self, concurrency: ToolConcurrency) -> Self {
        self.concurrency = concurrency;
        self
    }

    pub fn with_scope(mut self, scope: ToolScope) -> Self {
        self.scope = scope;
        self
    }

    pub fn with_streaming(mut self) -> Self {
        self.streaming = true;
        self
    }

    pub fn with_cancel(mut self) -> Self {
        self.supports_cancel = true;
        self
    }
}

/// Host-only discovery and execution metadata. Never serialized to the model.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolMeta {
    pub exposure: ToolExposure,
    pub category: String,
    pub keywords: Vec<String>,
    pub guidance: Option<String>,
}

impl ToolMeta {
    pub fn direct(category: impl Into<String>) -> Self {
        Self {
            exposure: ToolExposure::Direct,
            category: category.into(),
            ..Self::default()
        }
    }

    pub fn deferred(category: impl Into<String>) -> Self {
        Self {
            exposure: ToolExposure::Deferred,
            category: category.into(),
            ..Self::default()
        }
    }

    pub fn with_keywords(mut self, keywords: &[&str]) -> Self {
        self.keywords = keywords.iter().map(|value| (*value).to_owned()).collect();
        self
    }

    pub fn with_guidance(mut self, guidance: impl Into<String>) -> Self {
        self.guidance = Some(guidance.into());
        self
    }
}

/// Model-facing schema projection: only these fields may enter a provider request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// Tool descriptor used by the runtime and host policy.
///
/// `risk` and `meta` are host metadata and are skipped during serialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(skip)]
    pub risk: ToolRisk,
    #[serde(skip)]
    pub meta: ToolMeta,
    #[serde(skip)]
    pub capabilities: ToolCapabilities,
}

impl ToolSpec {
    pub fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name.clone(),
            description: self.description.clone(),
            parameters: self.parameters.clone(),
        }
    }

    pub fn exposure(&self) -> ToolExposure {
        self.meta.exposure
    }

    pub fn with_meta(mut self, meta: ToolMeta) -> Self {
        self.meta = meta;
        self
    }

    pub fn with_capabilities(mut self, capabilities: ToolCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    pub fn concurrency(&self) -> ToolConcurrency {
        self.capabilities.concurrency
    }

    pub fn timeout_ms(&self) -> Option<u64> {
        self.capabilities.timeout_ms
    }
}

/// Metadata-only tool directory. Registration rejects duplicate stable names;
/// execution remains the responsibility of the host's dispatcher.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolCatalog {
    specs: BTreeMap<String, ToolSpec>,
}

impl ToolCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a descriptor. Returns false and keeps the original binding when
    /// the stable name is already registered.
    pub fn insert(&mut self, spec: ToolSpec) -> bool {
        if self.specs.contains_key(&spec.name) {
            return false;
        }
        self.specs.insert(spec.name.clone(), spec);
        true
    }

    /// Replace an existing descriptor while preserving the old overwrite
    /// semantics of the legacy `ToolRegistry::register` API.
    pub fn upsert(&mut self, spec: ToolSpec) {
        self.specs.insert(spec.name.clone(), spec);
    }

    pub fn contains(&self, name: &str) -> bool {
        self.specs.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.specs.get(name)
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.get(name).map(|spec| spec.risk)
    }

    /// Stable, deterministic descriptor order.
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.specs.values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.specs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }
}

/// Streaming progress emitted by a long-running tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolProgress {
    Text { text: String },
    Custom { subkind: String, payload: Value },
}

impl ToolProgress {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn render_text(&self) -> String {
        match self {
            Self::Text { text } => text.clone(),
            Self::Custom { subkind, payload } => format!("{subkind}: {payload}"),
        }
    }
}

/// Model-facing tool output rendered by the runtime.
///
/// `Json` is the default for structured results; `Text` is for raw text or
/// pre-serialized tool results that should not be JSON-quoted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ToolOutput {
    Json(Value),
    Text(String),
}

impl ToolOutput {
    pub fn json(value: impl Into<Value>) -> Self {
        Self::Json(value.into())
    }

    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    pub fn render_text(&self) -> Result<String, String> {
        match self {
            Self::Json(value) => serde_json::to_string(value).map_err(|error| error.to_string()),
            Self::Text(text) => Ok(text.clone()),
        }
    }

    pub fn render_content(&self) -> Vec<ToolContent> {
        vec![ToolContent::text(
            self.render_text().unwrap_or_else(|error| error.to_string()),
        )]
    }
}

/// Trait implemented by typed tool outputs. `ToolOutput` covers most tools;
/// tools with a dedicated output struct can implement this directly.
pub trait ToolResult: Serialize + Send + 'static {
    fn render_text(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|error| error.to_string())
    }

    fn render_content(&self) -> Vec<ToolContent> {
        vec![ToolContent::text(
            self.render_text().unwrap_or_else(|error| error.to_string()),
        )]
    }
}

impl ToolResult for ToolOutput {
    fn render_text(&self) -> Result<String, String> {
        ToolOutput::render_text(self)
    }

    fn render_content(&self) -> Vec<ToolContent> {
        ToolOutput::render_content(self)
    }
}

impl ToolResult for String {
    fn render_text(&self) -> Result<String, String> {
        Ok(self.clone())
    }
}

impl ToolResult for serde_json::Value {
    fn render_text(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, risk: ToolRisk) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: name.into(),
            parameters: serde_json::json!({"type": "object"}),
            risk,
            ..Default::default()
        }
    }

    #[test]
    fn duplicate_names_keep_the_first_binding() {
        let mut catalog = ToolCatalog::new();
        assert!(catalog.insert(spec("canvas.move_node", ToolRisk::Write)));
        assert!(!catalog.insert(spec("canvas.move_node", ToolRisk::ReadOnly)));
        assert_eq!(catalog.risk("canvas.move_node"), Some(ToolRisk::Write));
        assert_eq!(catalog.len(), 1);
    }

    #[test]
    fn upsert_replaces_the_metadata_binding() {
        let mut catalog = ToolCatalog::new();
        catalog.insert(spec("canvas.move_node", ToolRisk::Write));
        catalog.upsert(spec("canvas.move_node", ToolRisk::ReadOnly));
        assert_eq!(catalog.risk("canvas.move_node"), Some(ToolRisk::ReadOnly));
    }

    #[test]
    fn specs_are_sorted_by_stable_name() {
        let mut catalog = ToolCatalog::new();
        catalog.insert(spec("canvas.query_graph", ToolRisk::ReadOnly));
        catalog.insert(spec("canvas.move_node", ToolRisk::Write));
        assert_eq!(
            catalog
                .specs()
                .into_iter()
                .map(|spec| spec.name)
                .collect::<Vec<_>>(),
            ["canvas.move_node", "canvas.query_graph"]
        );
    }
}
