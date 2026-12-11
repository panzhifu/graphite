use pg_geometry::{Point2D, Rect, Size2D};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{NodeFlags, NodeId, NodeTypeId, Port};

pub const DEFAULT_NODE_SIZE: Size2D = Size2D::new(160.0, 48.0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeTypeId,
    pub position: Point2D,
    pub size: Size2D,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_payload")]
    pub payload: Value,
    #[serde(default)]
    pub ports: Vec<Port>,
    #[serde(default)]
    pub flags: NodeFlags,
    #[serde(default)]
    pub z_order: u32,
}

fn default_payload() -> Value {
    serde_json::json!({})
}

impl Node {
    pub fn new(
        id: NodeId,
        kind: NodeTypeId,
        position: Point2D,
        size: Size2D,
        payload: Value,
    ) -> Self {
        Self {
            id,
            kind,
            position,
            size,
            title: String::new(),
            payload,
            ports: Vec::new(),
            flags: NodeFlags::default(),
            z_order: 0,
        }
    }

    pub fn with_z_order(mut self, z_order: u32) -> Self {
        self.z_order = z_order;
        self
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.position, self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_keeps_typed_fields() {
        let node = Node::new(
            NodeId::new(1),
            NodeTypeId::text(),
            Point2D::new(10.0, 20.0),
            DEFAULT_NODE_SIZE,
            serde_json::json!({ "text": "hello" }),
        );

        assert_eq!(node.kind, NodeTypeId::text());
        assert_eq!(node.payload["text"], "hello");
        assert_eq!(node.rect().left(), 10.0);
    }
}
