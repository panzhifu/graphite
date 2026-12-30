use graphite_company_model::MarkdownBlock;
use graphite_company_model::{CompanyContent, DocumentNode};
use pg_model::Node;

use super::{Panel, Row};

/// Decoded summary of a document node for painting.
pub(crate) struct Summary {
    pub title: String,
    /// Plain-text preview lines derived from the markdown blocks.
    pub lines: Vec<String>,
}

fn payload_of(node: &Node) -> Option<DocumentNode> {
    match CompanyContent::read(node).ok()? {
        CompanyContent::Document(value) => Some(value),
        CompanyContent::Skill(skill) => Some(skill.document),
        _ => None,
    }
}

fn block_text(block: &MarkdownBlock) -> Option<String> {
    match block {
        MarkdownBlock::Heading { text, .. }
        | MarkdownBlock::Paragraph { text }
        | MarkdownBlock::Code { text, .. }
        | MarkdownBlock::Formula { text } => Some(text.clone()),
        MarkdownBlock::ListItem { text, .. } => Some(format!("· {text}")),
        MarkdownBlock::Image { alt, .. } | MarkdownBlock::ExternalImage { alt, .. } => {
            Some(format!("[图片] {alt}"))
        }
    }
}

/// Read the document payload into a display [`Summary`], keeping at most
/// `max_lines` non-empty preview lines.
pub(crate) fn summary_of(node: &Node, max_lines: usize) -> Option<Summary> {
    let doc = payload_of(node)?;
    let lines = doc
        .body
        .blocks
        .iter()
        .filter_map(block_text)
        .filter(|text| !text.trim().is_empty())
        .take(max_lines)
        .collect();
    Some(Summary {
        title: doc.title,
        lines,
    })
}

/// Panel for a document node. Rows only reserve the default size; the preview
/// is painted by the dedicated branch in `paint/company.rs`.
pub(crate) fn document_panel() -> &'static Panel {
    const ROWS: &[Row] = &[Row::Text {
        key: "document.title",
        placeholder: "文档标题",
        lines: 1,
    }];
    const PANEL: Panel = Panel {
        title: "文档",
        width: 240.,
        rows: ROWS,
    };
    &PANEL
}

#[cfg(test)]
mod tests {
    use pg_model::{ActorId, Node, Revision, Transform2D};

    use super::*;

    fn test_node(json: Option<&str>) -> Node {
        let mut node = Node::new(
            graphite_company_model::TEXT_CARD,
            Transform2D::default(),
            Revision::new(0, ActorId::from_u128(1)),
        );
        if let Some(json) = json
            && let Ok(value) = serde_json::from_str(json)
        {
            node.content = CompanyContent::Document(value).content().unwrap();
        }
        node
    }

    const DOC_JSON: &str = r#"{"schema_version":1,"title":"周报","body":{"blocks":[
        {"kind":"heading","level":1,"text":"标题"},
        {"kind":"paragraph","text":"正文第一段"},
        {"kind":"paragraph","text":"正文第二段"}
    ]}}"#;

    #[test]
    fn summary_reads_title_and_lines() {
        let node = test_node(Some(DOC_JSON));
        let s = summary_of(&node, 3).expect("summary");
        assert_eq!(s.title, "周报");
        assert_eq!(s.lines, vec!["标题", "正文第一段", "正文第二段"]);
    }

    #[test]
    fn summary_respects_line_cap() {
        let node = test_node(Some(DOC_JSON));
        let s = summary_of(&node, 2).expect("summary");
        assert_eq!(s.lines.len(), 2);
    }

    #[test]
    fn summary_is_none_without_payload() {
        assert!(summary_of(&test_node(None), 3).is_none());
    }
}
