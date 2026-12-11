use pg_geometry::{Point2D, Size2D};
use pg_model::{Edge, Graph, Node, NodeId};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum GraphChange {
    AddNode {
        node: Node,
    },
    RemoveNode {
        node: Node,
        edges: Vec<Edge>,
    },
    MoveNode {
        id: NodeId,
        from: Point2D,
        to: Point2D,
    },
    EditPayload {
        id: NodeId,
        from: Value,
        to: Value,
        from_size: Size2D,
        to_size: Size2D,
    },
    AddEdge {
        edge: Edge,
    },
    RemoveEdge {
        edge: Edge,
    },
}

impl GraphChange {
    pub fn apply(&self, graph: &mut Graph) {
        match self {
            Self::AddNode { node } => graph.insert_node(node.clone()),
            Self::RemoveNode { node, .. } => {
                graph.remove_node(node.id);
            }
            Self::MoveNode { id, to, .. } => {
                let _ = graph.set_node_position(*id, *to);
            }
            Self::EditPayload {
                id, to, to_size, ..
            } => {
                let _ = graph.set_node_payload(*id, to.clone());
                let _ = graph.resize_node(*id, *to_size);
            }
            Self::AddEdge { edge } => graph.insert_edge(edge.clone()),
            Self::RemoveEdge { edge } => {
                graph.remove_edge(edge.id);
            }
        }
    }

    pub fn revert(&self, graph: &mut Graph) {
        match self {
            Self::AddNode { node } => {
                graph.remove_node(node.id);
            }
            Self::RemoveNode { node, edges } => {
                graph.insert_node(node.clone());
                for edge in edges {
                    graph.insert_edge(edge.clone());
                }
            }
            Self::MoveNode { id, from, .. } => {
                let _ = graph.set_node_position(*id, *from);
            }
            Self::EditPayload {
                id,
                from,
                from_size,
                ..
            } => {
                let _ = graph.set_node_payload(*id, from.clone());
                let _ = graph.resize_node(*id, *from_size);
            }
            Self::AddEdge { edge } => {
                graph.remove_edge(edge.id);
            }
            Self::RemoveEdge { edge } => graph.insert_edge(edge.clone()),
        }
    }

    pub fn remove_node(graph: &mut Graph, id: NodeId) -> Option<Self> {
        let node = graph.node(id)?.clone();
        let edges = graph.edges_connected_to(id).cloned().collect();
        graph.remove_node(id);
        Some(Self::RemoveNode { node, edges })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{DEFAULT_NODE_SIZE, EdgeId, EdgeKind, NodeId, NodeTypeId, TextPayload};

    fn node(id: u64, text: &str) -> Node {
        Node::new(
            NodeId::new(id),
            NodeTypeId::text(),
            Point2D::ORIGIN,
            DEFAULT_NODE_SIZE,
            TextPayload::new(text).to_value(),
        )
    }

    fn add_text(graph: &mut Graph, position: Point2D, text: &str) -> NodeId {
        graph.add_node(
            NodeTypeId::text(),
            position,
            DEFAULT_NODE_SIZE,
            TextPayload::new(text).to_value(),
        )
    }

    #[test]
    fn add_node_change_applies_and_reverts() {
        let mut graph = Graph::new();
        let change = GraphChange::AddNode {
            node: node(1, "hello"),
        };

        change.apply(&mut graph);
        assert_eq!(
            TextPayload::from_node(graph.node(NodeId::new(1)).unwrap()),
            Some(TextPayload::new("hello"))
        );

        change.revert(&mut graph);
        assert!(graph.node(NodeId::new(1)).is_none());
    }

    #[test]
    fn remove_node_change_restores_edges() {
        let mut graph = Graph::new();
        let a = add_text(&mut graph, Point2D::new(0.0, 0.0), "a");
        let b = add_text(&mut graph, Point2D::new(100.0, 0.0), "b");
        let edge_id = graph.add_edge(a, b, EdgeKind::Line).unwrap();

        let change = GraphChange::remove_node(&mut graph, a).unwrap();
        assert_eq!(graph.edge_count(), 0);

        change.revert(&mut graph);
        assert_eq!(graph.node_count(), 2);
        assert!(graph.edge(edge_id).is_some());
    }

    #[test]
    fn move_and_payload_changes_revert_to_previous_values() {
        let mut graph = Graph::new();
        let id = add_text(&mut graph, Point2D::ORIGIN, "before");

        let move_change = GraphChange::MoveNode {
            id,
            from: Point2D::ORIGIN,
            to: Point2D::new(20.0, 30.0),
        };
        let edit_change = GraphChange::EditPayload {
            id,
            from: TextPayload::new("before").to_value(),
            to: TextPayload::new("after").to_value(),
            from_size: DEFAULT_NODE_SIZE,
            to_size: Size2D::new(200.0, 60.0),
        };

        move_change.apply(&mut graph);
        edit_change.apply(&mut graph);
        assert_eq!(graph.node(id).unwrap().position, Point2D::new(20.0, 30.0));
        assert_eq!(
            TextPayload::from_node(graph.node(id).unwrap()),
            Some(TextPayload::new("after"))
        );

        edit_change.revert(&mut graph);
        move_change.revert(&mut graph);
        assert_eq!(graph.node(id).unwrap().position, Point2D::ORIGIN);
        assert_eq!(
            TextPayload::from_node(graph.node(id).unwrap()),
            Some(TextPayload::new("before"))
        );
    }

    #[test]
    fn edge_changes_apply_and_revert() {
        let mut graph = Graph::new();
        let first = add_text(&mut graph, Point2D::ORIGIN, "a");
        let second = add_text(&mut graph, Point2D::new(10.0, 0.0), "b");
        let edge = pg_model::Edge::new(EdgeId::new(5), first, second, EdgeKind::Line);
        let change = GraphChange::AddEdge { edge: edge.clone() };

        change.apply(&mut graph);
        assert!(graph.edge(edge.id).is_some());

        change.revert(&mut graph);
        assert!(graph.edge(edge.id).is_none());
    }
}
