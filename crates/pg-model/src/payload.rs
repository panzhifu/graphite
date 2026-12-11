use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Node;

pub const TEXT_PAYLOAD_TEXT_KEY: &str = "text";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextPayload {
    pub text: String,
}

impl TextPayload {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let text = value.get(TEXT_PAYLOAD_TEXT_KEY)?.as_str()?;
        Some(Self::new(text))
    }

    pub fn from_node(node: &Node) -> Option<Self> {
        Self::from_value(&node.payload)
    }

    pub fn to_value(self) -> Value {
        serde_json::json!({ TEXT_PAYLOAD_TEXT_KEY: self.text })
    }
}

impl Default for TextPayload {
    fn default() -> Self {
        Self::new("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DEFAULT_NODE_SIZE, NodeId, NodeTypeId};
    use pg_geometry::Point2D;

    #[test]
    fn text_payload_round_trip() {
        let payload = TextPayload::new("hello");
        let value = payload.clone().to_value();
        assert_eq!(TextPayload::from_value(&value), Some(payload));
    }

    #[test]
    fn text_payload_reads_from_node() {
        let node = Node::new(
            NodeId::new(1),
            NodeTypeId::text(),
            Point2D::ORIGIN,
            DEFAULT_NODE_SIZE,
            TextPayload::new("hello").to_value(),
        );
        assert_eq!(
            TextPayload::from_node(&node),
            Some(TextPayload::new("hello"))
        );
    }
}
