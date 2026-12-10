use crate::NodeId;
use pg_geometry::{Point2D, Rect, Size2D};
use serde::{Deserialize, Serialize};

pub const DEFAULT_NODE_SIZE: Size2D = Size2D::new(160.0, 48.0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    Text { text: String },
}

impl NodeKind {
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text } => text,
        }
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        match self {
            Self::Text { text: slot } => *slot = text.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub position: Point2D,
    pub size: Size2D,
    pub kind: NodeKind,
}

impl Node {
    pub fn new(id: NodeId, position: Point2D, size: Size2D, kind: NodeKind) -> Self {
        Self {
            id,
            position,
            size,
            kind,
        }
    }

    pub fn text_node(id: NodeId, position: Point2D, text: impl Into<String>) -> Self {
        Self::new(
            id,
            position,
            DEFAULT_NODE_SIZE,
            NodeKind::Text { text: text.into() },
        )
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.position, self.size)
    }

    pub fn text(&self) -> &str {
        self.kind.text()
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.kind.set_text(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_node_uses_default_size() {
        let node = Node::text_node(NodeId::new(1), Point2D::new(10.0, 20.0), "hello");

        assert_eq!(node.size, DEFAULT_NODE_SIZE);
        assert_eq!(node.text(), "hello");
        assert_eq!(node.rect().left(), 10.0);
    }
}
