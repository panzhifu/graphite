//! Descriptors for node types and their operations. Plugins declare these so
//! hosts (Inspector, context menus, Agent tools) can discover what can be done
//! with a node without hard-coding any kind-specific knowledge.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{KindId, Port};

pub const NOTE_KIND: KindId = crate::COMPOSITE_KIND;

/// Stable node kind for the lightweight default note (title + body attributes,
/// no composite block list).
pub const SIMPLE_NOTE_KIND: KindId = KindId::from_u128(11);

/// One operation available on a node type. `parameters` is a JSON Schema value
/// describing the accepted payload of `Custom` commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeOperationDescriptor {
    pub id: String,
    pub label: String,
    /// Restrict to a kind; `None` means applicable to all nodes.
    pub kind: Option<KindId>,
    pub parameters: serde_json::Value,
}

fn default_creatable() -> bool {
    true
}

/// Declarative metadata for a node kind.
///
/// Plugins that contribute a node kind through `Plugin::node_type` describe
/// everything the host needs to surface it in creation UIs: its display name,
/// search aliases, default size, and optional port layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeTypeDescriptor {
    pub kind: KindId,
    pub display_name: String,
    pub icon: Option<String>,
    pub default_size: (f64, f64),
    /// Extra search terms (English and localized) for creation palettes.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Whether users may create this kind from creation UIs.
    #[serde(default = "default_creatable")]
    pub creatable: bool,
    /// Explicit port layout for typed dataflow nodes. `None` or `Some(vec![])`
    /// means no ports; content nodes use portless node-to-node edges.
    #[serde(default)]
    pub ports: Option<Vec<Port>>,
}

/// Registry of node type metadata and operations contributed by plugins.
#[derive(Debug, Clone, Default)]
pub struct NodeOperationRegistry {
    operations: BTreeMap<String, NodeOperationDescriptor>,
    by_kind: BTreeMap<u128, Vec<String>>,
    types: BTreeMap<u128, NodeTypeDescriptor>,
}

impl NodeOperationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_type(&mut self, descriptor: NodeTypeDescriptor) {
        if let Err(error) = self.register_type_unique(descriptor) {
            log::warn!("{}", error.reason);
        }
    }

    pub fn register_type_unique(
        &mut self,
        descriptor: NodeTypeDescriptor,
    ) -> Result<(), crate::ValidationError> {
        if self.node_type(descriptor.kind).is_some() {
            return Err(crate::ValidationError {
                reason: "duplicate node type".into(),
            });
        }
        self.replace_type(descriptor);
        Ok(())
    }

    pub(crate) fn replace_type(&mut self, descriptor: NodeTypeDescriptor) {
        self.types
            .insert(descriptor.kind.get().as_u128(), descriptor);
    }

    pub fn register_operation(&mut self, operation: NodeOperationDescriptor) {
        if let Err(error) = self.register_operation_unique(operation) {
            log::warn!("{}", error.reason);
        }
    }

    pub fn register_operation_unique(
        &mut self,
        operation: NodeOperationDescriptor,
    ) -> Result<(), crate::ValidationError> {
        if self.operations.contains_key(&operation.id) {
            return Err(crate::ValidationError {
                reason: "duplicate node operation".into(),
            });
        }
        let id = operation.id.clone();
        if let Some(kind) = operation.kind {
            self.by_kind
                .entry(kind.get().as_u128())
                .or_default()
                .push(id.clone());
        }
        self.operations.insert(id, operation);
        Ok(())
    }

    pub fn descriptor(&self, id: &str) -> Option<&NodeOperationDescriptor> {
        self.operations.get(id)
    }

    pub fn operations_for(&self, kind: KindId) -> Vec<NodeOperationDescriptor> {
        let key = kind.get().as_u128();
        let mut result: Vec<NodeOperationDescriptor> = self
            .by_kind
            .get(&key)
            .into_iter()
            .flatten()
            .filter_map(|id| self.operations.get(id).cloned())
            .collect();
        result.extend(
            self.operations
                .values()
                .filter(|op| op.kind.is_none())
                .cloned(),
        );
        result
    }

    pub fn all_operations(&self) -> Vec<NodeOperationDescriptor> {
        self.operations.values().cloned().collect()
    }

    pub fn node_type(&self, kind: KindId) -> Option<&NodeTypeDescriptor> {
        self.types.get(&kind.get().as_u128())
    }

    pub fn node_types(&self) -> impl Iterator<Item = &NodeTypeDescriptor> {
        self.types.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_are_indexed_by_kind_and_global() {
        let kind = KindId::from_u128(1);
        let mut registry = NodeOperationRegistry::new();
        registry.register_operation(NodeOperationDescriptor {
            id: "shape.set_label".into(),
            label: "设置标签".into(),
            kind: Some(kind),
            parameters: serde_json::json!({ "type": "object" }),
        });
        registry.register_operation(NodeOperationDescriptor {
            id: "common.delete".into(),
            label: "删除".into(),
            kind: None,
            parameters: serde_json::json!({ "type": "object" }),
        });
        let ops = registry.operations_for(kind);
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().any(|op| op.id == "shape.set_label"));
        assert!(ops.iter().any(|op| op.id == "common.delete"));
    }

    #[test]
    fn node_type_descriptors_are_listed_in_registration_order() {
        let mut registry = NodeOperationRegistry::new();
        for id in [7, 3] {
            registry.register_type(NodeTypeDescriptor {
                kind: KindId::from_u128(id),
                display_name: format!("kind-{id}"),
                icon: None,
                default_size: (120.0, 80.0),
                aliases: vec!["alias".into()],
                creatable: true,
                ports: Some(vec![]),
            });
        }
        let names: Vec<_> = registry
            .node_types()
            .map(|descriptor| descriptor.display_name.as_str())
            .collect();
        assert_eq!(names, vec!["kind-3", "kind-7"]);
    }
}
