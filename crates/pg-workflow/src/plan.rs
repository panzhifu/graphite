use std::collections::BTreeMap;

use pg_model::{Document, EdgeId, NodeId};

use crate::{
    error::WorkflowError,
    model::{WORKFLOW_SCHEMA_VERSION, WorkflowEdge, WorkflowNode},
};

pub type ExecutionPlan = crate::model::ExecutionPlan;

impl crate::model::ExecutionPlan {
    pub fn from_document(document: &Document, entry: NodeId) -> Result<Self, WorkflowError> {
        if !document.nodes().contains(entry) {
            return Err(WorkflowError::UnknownNode { node: entry });
        }

        let mut nodes = BTreeMap::new();
        for (node_key, node) in document.nodes().iter() {
            let id = NodeId::from_u128(*node_key);
            let outgoing = document
                .edges()
                .iter()
                .filter_map(|(edge_key, edge)| {
                    if edge.source != id {
                        return None;
                    }
                    Some(WorkflowEdge {
                        id: EdgeId::from_u128(*edge_key),
                        kind: edge.kind,
                        source: edge.source,
                        target: edge.target,
                        attributes: edge.attributes.clone(),
                        hidden: edge.flags.contains(pg_model::EdgeFlags::HIDDEN),
                    })
                })
                .collect::<Vec<_>>();

            nodes.insert(
                *node_key,
                WorkflowNode {
                    id,
                    kind: node.kind,
                    parent: node.parent,
                    children: node.children.clone(),
                    attributes: node.attributes.clone(),
                    hidden: node.flags.contains(pg_model::NodeFlags::HIDDEN),
                    locked: node.flags.contains(pg_model::NodeFlags::LOCKED),
                    outgoing,
                },
            );
        }

        Ok(Self {
            schema_version: WORKFLOW_SCHEMA_VERSION,
            document: document.id,
            entry,
            nodes,
        })
    }
}
