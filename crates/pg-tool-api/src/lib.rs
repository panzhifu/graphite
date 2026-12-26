//! Shared tool contracts and optional host-side dispatch.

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

#[cfg(feature = "runtime")]
mod runtime;
#[cfg(feature = "runtime")]
pub use runtime::{AccessDenied, Principal, ToolRuntime};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Risk class used by the permission policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRisk {
    #[default]
    ReadOnly,
    Write,
    Shell,
    Network,
    Unknown,
}

/// Descriptor sent to the model and used by host permission checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default)]
    pub risk: ToolRisk,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, risk: ToolRisk) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: name.into(),
            parameters: serde_json::json!({"type": "object"}),
            risk,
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
