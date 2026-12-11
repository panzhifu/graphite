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

    pub fn text_node(id: NodeId, position: Point2D, text: impl Into<String>) -> Self {
        Self::new(
            id,
            NodeTypeId::text(),
            position,
            DEFAULT_NODE_SIZE,
            serde_json::json!({ "text": text.into() }),
        )
    }

    pub fn text_node_with_size(
        id: NodeId,
        position: Point2D,
        size: Size2D,
        text: impl Into<String>,
    ) -> Self {
        Self::new(
            id,
            NodeTypeId::text(),
            position,
            size,
            serde_json::json!({ "text": text.into() }),
        )
    }

    pub fn with_z_order(mut self, z_order: u32) -> Self {
        self.z_order = z_order;
        self
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.position, self.size)
    }

    pub fn text(&self) -> &str {
        self.payload
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        if !self.kind.is_text() {
            self.kind = NodeTypeId::text();
        }
        let text = text.into();
        match self.payload.as_object_mut() {
            Some(object) => {
                object.insert("text".to_string(), Value::String(text));
            }
            None => {
                self.payload = serde_json::json!({ "text": text });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_node_uses_default_size() {
        let node = Node::text_node(NodeId::new(1), Point2D::new(10.0, 20.0), "hello");

        assert_eq!(node.size, DEFAULT_NODE_SIZE);
        assert_eq!(node.kind, NodeTypeId::text());
        assert_eq!(node.text(), "hello");
        assert_eq!(node.rect().left(), 10.0);
    }

    #[test]
    fn set_text_updates_payload() {
        let mut node = Node::text_node(NodeId::new(1), Point2D::ORIGIN, "before");
        node.set_text("after");
        assert_eq!(node.text(), "after");
    }

    #[test]
    fn missing_text_is_empty() {
        let node = Node::new(
            NodeId::new(1),
            NodeTypeId::new("plugin.custom"),
            Point2D::ORIGIN,
            DEFAULT_NODE_SIZE,
            serde_json::json!({}),
        );
        assert_eq!(node.text(), "");
    }
}
