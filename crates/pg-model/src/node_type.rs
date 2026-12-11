use std::fmt;

use serde::{Deserialize, Serialize};

/// Stable identifier for a node type.
///
/// Uses an owned string so plugins can register node types at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeTypeId(String);

impl NodeTypeId {
    pub const TEXT_ID: &'static str = "node.text";
    pub const UNKNOWN_ID: &'static str = "node.unknown";

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn text() -> Self {
        Self::new(Self::TEXT_ID)
    }

    pub fn unknown() -> Self {
        Self::new(Self::UNKNOWN_ID)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_text(&self) -> bool {
        self.0 == Self::TEXT_ID
    }

    pub fn is_unknown(&self) -> bool {
        self.0 == Self::UNKNOWN_ID
    }
}

impl From<&str> for NodeTypeId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for NodeTypeId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Display for NodeTypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_node_type_has_stable_id() {
        assert_eq!(NodeTypeId::text().as_str(), "node.text");
        assert!(NodeTypeId::text().is_text());
    }

    #[test]
    fn node_type_serializes_as_plain_string() {
        let id = NodeTypeId::new("plugin.custom");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"plugin.custom\"");
    }
}
