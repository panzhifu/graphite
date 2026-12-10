use crate::{EdgeId, NodeId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum EdgeKind {
    Line,
    Bezier { curvature: f32 },
}

impl EdgeKind {
    pub fn bezier(curvature: f32) -> Self {
        Self::Bezier { curvature }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
}

impl Edge {
    pub fn new(id: EdgeId, from: NodeId, to: NodeId, kind: EdgeKind) -> Self {
        Self { id, from, to, kind }
    }

    pub fn connects(&self, a: NodeId, b: NodeId) -> bool {
        (self.from == a && self.to == b) || (self.from == b && self.to == a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_is_symmetric() {
        let edge = Edge::new(
            EdgeId::new(1),
            NodeId::new(2),
            NodeId::new(3),
            EdgeKind::Line,
        );

        assert!(edge.connects(NodeId::new(2), NodeId::new(3)));
        assert!(edge.connects(NodeId::new(3), NodeId::new(2)));
        assert!(!edge.connects(NodeId::new(2), NodeId::new(4)));
    }
}
