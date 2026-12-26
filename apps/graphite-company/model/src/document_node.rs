use serde::{Deserialize, Serialize};

use crate::markdown::MarkdownDoc;
/// Current schema version of a [`DocumentNode`] payload.
pub const DOCUMENT_NODE_VERSION: u32 = 1;

/// Complete document payload for nodes.
///
/// The node *is* the document; `body` carries the full markdown block tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentNode {
    pub schema_version: u32,
    pub title: String,
    pub body: MarkdownDoc,
}

impl DocumentNode {
    /// Build an empty document node with the given title.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            schema_version: DOCUMENT_NODE_VERSION,
            title: title.into(),
            body: MarkdownDoc::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::MarkdownBlock;

    fn sample() -> DocumentNode {
        DocumentNode {
            schema_version: DOCUMENT_NODE_VERSION,
            title: "项目周报".into(),
            body: MarkdownDoc {
                blocks: vec![
                    MarkdownBlock::Heading {
                        level: 1,
                        text: "项目周报".into(),
                    },
                    MarkdownBlock::Paragraph {
                        text: "本周完成三类节点的数据契约。".into(),
                    },
                ],
            },
        }
    }

    #[test]
    fn round_trips_through_attribute_json() {
        let node = sample();
        let json = serde_json::to_string(&node).unwrap();
        let back: DocumentNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, back);
    }

    #[test]
    fn empty_document_round_trips() {
        let node = DocumentNode::new("空文档");
        let json = serde_json::to_string(&node).unwrap();
        let back: DocumentNode = serde_json::from_str(&json).unwrap();
        assert_eq!(back, node);
        assert!(back.body.is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let raw = r#"{"schema_version":1,"title":"t","body":{"blocks":[]},"extra":1}"#;
        assert!(serde_json::from_str::<DocumentNode>(raw).is_err());
    }

    #[test]
    fn missing_required_fields_are_rejected() {
        let raw = r#"{"schema_version":1,"title":"t"}"#;
        assert!(serde_json::from_str::<DocumentNode>(raw).is_err());
    }
}
