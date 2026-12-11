use serde::{Deserialize, Serialize};

use crate::{
    ConnectionSide, DEFAULT_INPUT_PORT, DEFAULT_NODE_SIZE, DEFAULT_OUTPUT_PORT, Edge, EdgeId,
    EdgeKind, Node, NodeId,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LegacyNodeKind {
    Text { text: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegacyNode {
    pub id: NodeId,
    pub position: pg_geometry::Point2D,
    pub size: pg_geometry::Size2D,
    pub kind: LegacyNodeKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegacyEdge {
    pub id: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    #[serde(default)]
    pub from_side: ConnectionSide,
    #[serde(default)]
    pub to_side: ConnectionSide,
}

impl From<LegacyNode> for Node {
    fn from(legacy: LegacyNode) -> Self {
        let LegacyNodeKind::Text { text } = legacy.kind;
        Node::text_node_with_size(legacy.id, legacy.position, legacy.size, text)
    }
}

impl From<LegacyEdge> for Edge {
    fn from(legacy: LegacyEdge) -> Self {
        Edge::with_ports(
            legacy.id,
            legacy.from,
            DEFAULT_OUTPUT_PORT.into(),
            legacy.to,
            DEFAULT_INPUT_PORT.into(),
            legacy.kind,
        )
        .set_sides(legacy.from_side, legacy.to_side)
    }
}

pub fn migrate_legacy_nodes(nodes: Vec<LegacyNode>) -> Vec<Node> {
    nodes.into_iter().map(Node::from).collect()
}

pub fn migrate_legacy_edges(edges: Vec<LegacyEdge>) -> Vec<Edge> {
    edges.into_iter().map(Edge::from).collect()
}

pub fn legacy_text_node(id: u64, text: impl Into<String>) -> LegacyNode {
    LegacyNode {
        id: NodeId::new(id),
        position: pg_geometry::Point2D::ORIGIN,
        size: DEFAULT_NODE_SIZE,
        kind: LegacyNodeKind::Text { text: text.into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeTypeId;

    #[test]
    fn legacy_node_migrates_to_text_node() {
        let legacy = legacy_text_node(1, "hello");
        let node = Node::from(legacy);

        assert_eq!(node.id, NodeId::new(1));
        assert_eq!(node.kind, NodeTypeId::text());
        assert_eq!(node.text(), "hello");
    }

    #[test]
    fn legacy_edge_migrates_with_default_ports() {
        let edge = Edge::from(LegacyEdge {
            id: EdgeId::new(1),
            from: NodeId::new(2),
            to: NodeId::new(3),
            kind: EdgeKind::Line,
            from_side: ConnectionSide::Auto,
            to_side: ConnectionSide::Auto,
        });

        assert_eq!(edge.from_port.as_str(), DEFAULT_OUTPUT_PORT);
        assert_eq!(edge.to_port.as_str(), DEFAULT_INPUT_PORT);
    }
}
