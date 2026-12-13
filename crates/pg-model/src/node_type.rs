//! Descriptors for node types and their operations. Plugins declare these so
//! hosts (Inspector, context menus, Agent tools) can discover what can be done
//! with a node without hard-coding any kind-specific knowledge.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::KindId;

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

/// Declarative metadata for a node kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeTypeDescriptor {
    pub kind: KindId,
    pub display_name: String,
    pub icon: Option<String>,
    pub default_size: (f64, f64),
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
        self.types
            .insert(descriptor.kind.get().as_u128(), descriptor);
    }

    pub fn register_operation(&mut self, operation: NodeOperationDescriptor) {
        let id = operation.id.clone();
        if let Some(kind) = operation.kind {
            self.by_kind
                .entry(kind.get().as_u128())
                .or_default()
                .push(id.clone());
        }
        self.operations.insert(id, operation);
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
}
