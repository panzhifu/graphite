use std::collections::HashMap;

use crate::{
    ConnectionSide, DEFAULT_NODE_SIZE, Edge, EdgeId, EdgeKind, Node, NodeId, NodeTypeId, PortId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    UnknownNode(NodeId),
    UnknownEdge(EdgeId),
    UnknownNodeType(NodeTypeId),
    UnknownPort(NodeId, PortId),
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownNode(id) => write!(f, "unknown node: {id}"),
            Self::UnknownEdge(id) => write!(f, "unknown edge: {id}"),
            Self::UnknownNodeType(id) => write!(f, "unknown node type: {id}"),
            Self::UnknownPort(node, port) => write!(f, "unknown port {port} on node {node}"),
        }
    }
}

impl std::error::Error for GraphError {}

#[derive(Debug, Clone, PartialEq)]
pub struct Graph {
    nodes: HashMap<NodeId, Node>,
    edges: HashMap<EdgeId, Edge>,
    next_node_id: u64,
    next_edge_id: u64,
}

impl Default for Graph {
    fn default() -> Self {
        Self::new()
    }
}

impl Graph {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            edges: HashMap::new(),
            next_node_id: 1,
            next_edge_id: 1,
        }
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(&id)
    }

    pub fn node_at(&self, point: pg_geometry::Point2D) -> Option<NodeId> {
        self.nodes
            .values()
            .filter(|node| !node.flags.hidden && node.rect().contains_point(point))
            .max_by_key(|node| (node.z_order, node.id))
            .map(|node| node.id)
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.edges.clear();
        self.next_node_id = 1;
        self.next_edge_id = 1;
    }

    pub fn restore(&mut self, nodes: Vec<Node>, edges: Vec<Edge>) {
        self.clear();
        for node in nodes {
            self.insert_node(node);
        }
        for edge in edges {
            self.insert_edge(edge);
        }
    }

    pub fn edge(&self, id: EdgeId) -> Option<&Edge> {
        self.edges.get(&id)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    pub fn edges(&self) -> impl Iterator<Item = &Edge> {
        self.edges.values()
    }

    pub fn add_node(
        &mut self,
        position: pg_geometry::Point2D,
        size: pg_geometry::Size2D,
        text: impl Into<String>,
    ) -> NodeId {
        self.add_node_with_kind(NodeTypeId::text(), position, size, node_text_payload(text))
    }

    pub fn add_node_with_kind(
        &mut self,
        kind: NodeTypeId,
        position: pg_geometry::Point2D,
        size: pg_geometry::Size2D,
        payload: serde_json::Value,
    ) -> NodeId {
        let id = NodeId::new(self.next_node_id);
        self.next_node_id += 1;
        let z_order = self.nodes.len() as u32;
        let node = Node::new(id, kind, position, size, payload).with_z_order(z_order);
        self.nodes.insert(id, node);
        id
    }

    pub fn add_text_node(
        &mut self,
        position: pg_geometry::Point2D,
        text: impl Into<String>,
    ) -> NodeId {
        self.add_node(position, DEFAULT_NODE_SIZE, text)
    }

    pub fn remove_node(&mut self, id: NodeId) -> Option<Node> {
        let connected: Vec<EdgeId> = self
            .edges
            .values()
            .filter(|edge| edge.from == id || edge.to == id)
            .map(|edge| edge.id)
            .collect();

        for edge_id in connected {
            self.edges.remove(&edge_id);
        }

        self.nodes.remove(&id)
    }

    pub fn add_edge(
        &mut self,
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
    ) -> Result<EdgeId, GraphError> {
        self.add_edge_with_ports(from, PortId::output(), to, PortId::input(), kind)
    }

    pub fn add_edge_with_ports(
        &mut self,
        from: NodeId,
        from_port: PortId,
        to: NodeId,
        to_port: PortId,
        kind: EdgeKind,
    ) -> Result<EdgeId, GraphError> {
        let Some(from_node) = self.nodes.get(&from) else {
            return Err(GraphError::UnknownNode(from));
        };
        let Some(to_node) = self.nodes.get(&to) else {
            return Err(GraphError::UnknownNode(to));
        };

        validate_port(from_node, &from_port)?;
        validate_port(to_node, &to_port)?;

        let from_side = ConnectionSide::Auto.resolved(from_node.rect(), to_node.rect());
        let to_side = from_side.opposite();

        let id = EdgeId::new(self.next_edge_id);
        self.next_edge_id += 1;
        self.edges.insert(
            id,
            Edge::with_ports(id, from, from_port, to, to_port, kind).set_sides(from_side, to_side),
        );
        Ok(id)
    }

    pub fn remove_edge(&mut self, id: EdgeId) -> Option<Edge> {
        self.edges.remove(&id)
    }

    pub fn move_node(
        &mut self,
        id: NodeId,
        delta: pg_geometry::Vector2D,
    ) -> Result<(), GraphError> {
        let node = self.node_mut(id).ok_or(GraphError::UnknownNode(id))?;
        node.position = node.position.translate(delta);
        Ok(())
    }

    pub fn set_node_position(
        &mut self,
        id: NodeId,
        position: pg_geometry::Point2D,
    ) -> Result<(), GraphError> {
        let node = self.node_mut(id).ok_or(GraphError::UnknownNode(id))?;
        node.position = position;
        Ok(())
    }

    pub fn resize_node(&mut self, id: NodeId, size: pg_geometry::Size2D) -> Result<(), GraphError> {
        let node = self.node_mut(id).ok_or(GraphError::UnknownNode(id))?;
        node.size = size;
        Ok(())
    }

    pub fn insert_node(&mut self, node: Node) {
        self.next_node_id = self.next_node_id.max(node.id.get() + 1);
        self.nodes.insert(node.id, node);
    }

    pub fn insert_edge(&mut self, edge: Edge) {
        self.next_edge_id = self.next_edge_id.max(edge.id.get() + 1);
        self.edges.insert(edge.id, edge);
    }

    pub fn set_node_text(&mut self, id: NodeId, text: impl Into<String>) -> Result<(), GraphError> {
        let node = self.node_mut(id).ok_or(GraphError::UnknownNode(id))?;
        node.set_text(text);
        Ok(())
    }

    pub fn edges_connected_to(&self, node_id: NodeId) -> impl Iterator<Item = &Edge> {
        self.edges
            .values()
            .filter(move |edge| edge.from == node_id || edge.to == node_id)
    }

    pub fn bounding_rect(&self) -> Option<pg_geometry::Rect> {
        let mut rects = self.nodes.values().map(Node::rect);
        let first = rects.next()?;

        Some(rects.fold(first, |acc, rect| {
            pg_geometry::Rect::from_min_max(
                pg_geometry::Point2D::new(acc.left().min(rect.left()), acc.top().min(rect.top())),
                pg_geometry::Point2D::new(
                    acc.right().max(rect.right()),
                    acc.bottom().max(rect.bottom()),
                ),
            )
        }))
    }
}

fn node_text_payload(text: impl Into<String>) -> serde_json::Value {
    serde_json::json!({ "text": text.into() })
}

fn validate_port(node: &Node, port: &PortId) -> Result<(), GraphError> {
    if node.ports.is_empty()
        && (port.as_str() == crate::DEFAULT_INPUT_PORT
            || port.as_str() == crate::DEFAULT_OUTPUT_PORT)
    {
        return Ok(());
    }
    if node.ports.iter().any(|candidate| candidate.id == *port) {
        return Ok(());
    }
    Err(GraphError::UnknownPort(node.id, port.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_geometry::{Point2D, Size2D, Vector2D};

    #[test]
    fn removing_node_removes_connected_edges() {
        let mut graph = Graph::new();
        let a = graph.add_text_node(Point2D::new(0.0, 0.0), "a");
        let b = graph.add_text_node(Point2D::new(100.0, 0.0), "b");
        let c = graph.add_text_node(Point2D::new(200.0, 0.0), "c");
        let ab = graph.add_edge(a, b, EdgeKind::Line).unwrap();
        let bc = graph.add_edge(b, c, EdgeKind::Line).unwrap();

        assert_eq!(graph.edge_count(), 2);

        let removed = graph.remove_node(b).unwrap();

        assert_eq!(removed.id, b);
        assert_eq!(graph.node_count(), 2);
        assert_eq!(graph.edge_count(), 0);
        assert!(graph.edge(ab).is_none());
        assert!(graph.edge(bc).is_none());
    }

    #[test]
    fn add_edge_rejects_unknown_node_without_consuming_id() {
        let mut graph = Graph::new();
        let a = graph.add_text_node(Point2D::ORIGIN, "a");

        let error = graph
            .add_edge(a, NodeId::new(999), EdgeKind::Line)
            .unwrap_err();

        assert_eq!(error, GraphError::UnknownNode(NodeId::new(999)));
        assert_eq!(graph.edge_count(), 0);

        let b = graph.add_text_node(Point2D::new(10.0, 10.0), "b");
        let edge_id = graph.add_edge(a, b, EdgeKind::Line).unwrap();
        assert_eq!(edge_id, EdgeId::new(1));
    }

    #[test]
    fn bounding_rect_covers_all_nodes() {
        let mut graph = Graph::new();
        graph.add_node(Point2D::new(0.0, 0.0), Size2D::new(10.0, 10.0), "a");
        graph.add_node(Point2D::new(50.0, 30.0), Size2D::new(20.0, 40.0), "b");

        let rect = graph.bounding_rect().unwrap();

        assert_eq!(rect.left(), 0.0);
        assert_eq!(rect.top(), 0.0);
        assert_eq!(rect.right(), 70.0);
        assert_eq!(rect.bottom(), 70.0);
    }

    #[test]
    fn node_at_returns_topmost_hit_node() {
        let mut graph = Graph::new();
        let lower = graph.add_node(Point2D::ORIGIN, Size2D::new(50.0, 50.0), "lower");
        let upper = graph.add_node(Point2D::ORIGIN, Size2D::new(50.0, 50.0), "upper");

        assert_eq!(graph.node_at(Point2D::new(10.0, 10.0)), Some(upper));
        assert_eq!(graph.node_at(Point2D::new(100.0, 100.0)), None);
        assert!(lower < upper);
    }

    #[test]
    fn set_node_position_updates_position() {
        let mut graph = Graph::new();
        let id = graph.add_text_node(Point2D::ORIGIN, "node");

        graph
            .set_node_position(id, Point2D::new(30.0, 40.0))
            .unwrap();

        assert_eq!(graph.node(id).unwrap().position, Point2D::new(30.0, 40.0));
    }

    #[test]
    fn insert_node_and_edge_restore_exact_ids() {
        let mut graph = Graph::new();
        let node = Node::text_node(NodeId::new(9), Point2D::ORIGIN, "restored");
        let edge = Edge::new(EdgeId::new(7), node.id, node.id, EdgeKind::Line);

        graph.insert_node(node.clone());
        graph.insert_edge(edge.clone());

        assert_eq!(graph.node(NodeId::new(9)), Some(&node));
        assert_eq!(graph.edge(EdgeId::new(7)), Some(&edge));
        assert_eq!(
            graph.add_text_node(Point2D::ORIGIN, "next"),
            NodeId::new(10)
        );
    }

    #[test]
    fn mutations_report_unknown_nodes() {
        let mut graph = Graph::new();
        let missing = NodeId::new(7);

        assert_eq!(
            graph.move_node(missing, Vector2D::new(1.0, 2.0)),
            Err(GraphError::UnknownNode(missing))
        );
        assert_eq!(
            graph.set_node_text(missing, "x"),
            Err(GraphError::UnknownNode(missing))
        );
    }
}
