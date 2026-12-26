//! Minimal Markdown exchange format for Graphite documents.
//!
//! The authoritative representation stays the Graphite document itself
//! (nodes, attributes and composite blocks). Markdown is only an import /
//! export format: [`parse_markdown`] turns Markdown into a plain
//! [`MarkdownDoc`], [`render_markdown`] turns it back, and
//! [`markdown_to_composite`] / [`composite_to_markdown`] map between a
//! [`MarkdownDoc`] and the existing [`CompositeBlocks`] payload of a
//! composite note node. Nothing here touches `DocState` or the command
//! engine; applying the resulting blocks to a node is a later, serialised
//! wiring step through `CommandEngine` (see `CompositeBlocks::write_command`).
//!
//! Semantic mapping onto today's block schema (v2 has no heading or list
//! kinds, so heading level and list depth/ordering are encoded in the
//! paragraph text and decoded again on export):
//!
//! - `#` … `######` heading -> paragraph block, text `"#" * level + " " + text`
//! - list item -> paragraph block, text = 2-space indent per depth level plus
//!   `- ` (unordered) or the 1-based position (ordered)
//! - other text -> paragraph block, links/images kept as inline Markdown
//! - fenced code -> code block (the fence language is exchange-only and is
//!   dropped by the composite mapping; schema v2 has nowhere to store it)
//! - `$$ … $$` block -> formula block
//! - `![alt](graphite-asset:<hash>)` -> image block whose [`AssetRef`] comes
//!   from the caller's resolver; bytes never travel through Markdown
//!
//! The first heading of a document maps to the simple-note `note.title`
//! attribute ([`document_title`]); every other block maps to composite
//! blocks. A node on another canvas is referenced with the existing
//! [`CanvasRef`](crate::CanvasRef) (`DocumentId` + `NodeId`), which already
//! carries the stable cross-canvas identity Markdown links cannot express.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use graphite_notes::{BlockKind, CompositeBlocks, ContentBlock};
use pg_model::AssetRef;

/// Scheme prefix for image destinations that reference stored asset bytes.
pub const ASSET_SCHEME: &str = "graphite-asset:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
#[serde(deny_unknown_fields)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        text: String,
    },
    ListItem {
        ordered: bool,
        /// 1-based position among ordered siblings at the same depth, or the
        /// source number for unordered items (`0` normalised away on parse).
        index: usize,
        depth: usize,
        text: String,
    },
    Code {
        language: Option<String>,
        text: String,
    },
    Formula {
        text: String,
    },
    /// Standalone image line referencing stored bytes by hash.
    Image {
        alt: String,
        asset_hash: String,
    },
    /// Standalone image line pointing at an external URL. Kept in the
    /// exchange model; converting it to composite blocks needs a resolver
    /// that downloads/stores the bytes first.
    ExternalImage {
        alt: String,
        url: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkdownDoc {
    pub blocks: Vec<MarkdownBlock>,
}

impl MarkdownDoc {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Text of the first heading, i.e. the document title semantics.
    pub fn title(&self) -> Option<&str> {
        self.blocks.iter().find_map(|block| match block {
            MarkdownBlock::Heading { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }
}

/// Title to store in a simple note's `note.title` attribute, if any.
pub fn document_title(doc: &MarkdownDoc) -> Option<&str> {
    doc.title()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownError {
    /// Input was empty or whitespace only.
    EmptyDocument,
    /// A fenced code block or `$$` formula was never closed (1-based line).
    UnclosedFence { line: usize },
    /// Heading marker with no text or more than six `#`.
    InvalidHeading { line: usize },
    /// Unbalanced `[…](…)` link/image syntax on the given line.
    MalformedLink { line: usize },
    /// `graphite-asset:<hash>` with no resolver match.
    UnresolvedAsset { hash: String },
    /// External image cannot become a composite block without stored bytes.
    ExternalImageWithoutAsset { url: String },
    /// A media composite block carried no asset reference.
    MissingAsset { block_index: usize },
}

impl fmt::Display for MarkdownError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyDocument => write!(f, "markdown document is empty"),
            Self::UnclosedFence { line } => write!(f, "unclosed fence starting at line {line}"),
            Self::InvalidHeading { line } => write!(f, "invalid heading at line {line}"),
            Self::MalformedLink { line } => {
                write!(f, "malformed link or image syntax at line {line}")
            }
            Self::UnresolvedAsset { hash } => write!(f, "unresolved asset reference: {hash}"),
            Self::ExternalImageWithoutAsset { url } => {
                write!(f, "external image has no stored asset: {url}")
            }
            Self::MissingAsset { block_index } => {
                write!(f, "media block {block_index} carries no asset reference")
            }
        }
    }
}

impl std::error::Error for MarkdownError {}

impl pg_error::StructuredError for MarkdownError {
    fn code(&self) -> pg_error::ErrorCode {
        pg_error::ErrorCode::InvalidArgument
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::UnclosedFence { line } | Self::InvalidHeading { line } => {
                fields.insert("line".into(), line.to_string());
            }
            Self::MalformedLink { line } => {
                fields.insert("line".into(), line.to_string());
            }
            Self::UnresolvedAsset { hash } => {
                fields.insert("asset_hash".into(), hash.clone());
            }
            Self::ExternalImageWithoutAsset { url } => {
                fields.insert("url".into(), url.clone());
            }
            Self::MissingAsset { block_index } => {
                fields.insert("block_index".into(), block_index.to_string());
            }
            Self::EmptyDocument => {}
        }
        fields
    }
}

impl From<MarkdownError> for pg_error::AppError {
    fn from(error: MarkdownError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

fn check_links(text: &str, line: usize) -> Result<(), MarkdownError> {
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after_label = &rest[open + 1..];
        let Some(label_end) = after_label.find(']') else {
            return Err(MarkdownError::MalformedLink { line });
        };
        let after = &after_label[label_end + 1..];
        if !after.starts_with('(') {
            // A bracketed word without `(...)` is plain text, not a link.
            rest = after;
            continue;
        }
        let Some(close) = after.find(')') else {
            return Err(MarkdownError::MalformedLink { line });
        };
        if after[1..close].trim().is_empty() {
            return Err(MarkdownError::MalformedLink { line });
        }
        rest = &after[close + 1..];
    }
    Ok(())
}

/// Split a standalone `![alt](dest)` line, if the whole line is one image.
fn standalone_image(line: &str) -> Option<(String, String)> {
    let inner = line.strip_prefix("![")?;
    let label_end = inner.find("](")?;
    let dest_and_close = &inner[label_end + 2..];
    let dest_end = dest_and_close.find(')')?;
    if dest_and_close[dest_end + 1..].trim().is_empty() {
        Some((
            inner[..label_end].to_owned(),
            dest_and_close[..dest_end].trim().to_owned(),
        ))
    } else {
        None
    }
}

fn heading_of(line: &str) -> Option<Result<MarkdownBlock, MarkdownErrorKind>> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || line.as_bytes().get(hashes) != Some(&b' ') {
        return None;
    }
    if hashes > 6 {
        return Some(Err(MarkdownErrorKind::InvalidHeading));
    }
    let text = line[hashes + 1..].trim();
    if text.is_empty() {
        return Some(Err(MarkdownErrorKind::InvalidHeading));
    }
    Some(Ok(MarkdownBlock::Heading {
        level: hashes as u8,
        text: text.to_owned(),
    }))
}

enum MarkdownErrorKind {
    InvalidHeading,
}

fn list_item_of(line: &str) -> Option<MarkdownBlock> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent % 2 != 0 {
        return None;
    }
    let rest = &line[indent..];
    let depth = indent / 2;
    if let Some(text) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")) {
        return Some(MarkdownBlock::ListItem {
            ordered: false,
            index: 0,
            depth,
            text: text.to_owned(),
        });
    }
    let digits: usize = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0
        && rest[digits..].starts_with(". ")
        && let Ok(index) = rest[..digits].parse::<usize>()
    {
        return Some(MarkdownBlock::ListItem {
            ordered: true,
            index,
            depth,
            text: rest[digits + 2..].to_owned(),
        });
    }
    None
}

/// Parse the supported Markdown subset. Empty input and malformed fences,
/// headings or links are explicit errors, never silently dropped content.
pub fn parse_markdown(input: &str) -> Result<MarkdownDoc, MarkdownError> {
    if input.trim().is_empty() {
        return Err(MarkdownError::EmptyDocument);
    }
    let mut blocks: Vec<MarkdownBlock> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut lines = input.lines().enumerate().peekable();

    macro_rules! flush_paragraph {
        () => {
            if !paragraph.is_empty() {
                blocks.push(MarkdownBlock::Paragraph {
                    text: paragraph.join("\n"),
                });
                paragraph.clear();
            }
        };
    }

    while let Some((index, line)) = lines.next() {
        let lineno = index + 1;
        let trimmed = line.trim();

        if let Some(fence) = trimmed.strip_prefix("```") {
            flush_paragraph!();
            let language = fence.trim();
            let language = if language.is_empty() {
                None
            } else {
                Some(language.to_owned())
            };
            let mut body: Vec<&str> = Vec::new();
            let mut closed = false;
            for (_, inner) in lines.by_ref() {
                if inner.trim() == "```" {
                    closed = true;
                    break;
                }
                body.push(inner);
            }
            if !closed {
                return Err(MarkdownError::UnclosedFence { line: lineno });
            }
            blocks.push(MarkdownBlock::Code {
                language,
                text: body.join("\n"),
            });
            continue;
        }

        if trimmed == "$$" {
            flush_paragraph!();
            let mut body: Vec<&str> = Vec::new();
            let mut closed = false;
            for (_, inner) in lines.by_ref() {
                if inner.trim() == "$$" {
                    closed = true;
                    break;
                }
                body.push(inner);
            }
            if !closed {
                return Err(MarkdownError::UnclosedFence { line: lineno });
            }
            blocks.push(MarkdownBlock::Formula {
                text: body.join("\n"),
            });
            continue;
        }

        if trimmed.is_empty() {
            flush_paragraph!();
            continue;
        }

        if let Some(heading) = heading_of(line) {
            flush_paragraph!();
            match heading {
                Ok(block) => {
                    if let MarkdownBlock::Heading { text, .. } = &block {
                        check_links(text, lineno)?;
                    }
                    blocks.push(block);
                }
                Err(MarkdownErrorKind::InvalidHeading) => {
                    return Err(MarkdownError::InvalidHeading { line: lineno });
                }
            }
            continue;
        }

        if let Some((alt, dest)) = standalone_image(trimmed) {
            flush_paragraph!();
            if let Some(hash) = dest.strip_prefix(ASSET_SCHEME) {
                if hash.trim().is_empty() {
                    return Err(MarkdownError::MalformedLink { line: lineno });
                }
                blocks.push(MarkdownBlock::Image {
                    alt,
                    asset_hash: hash.trim().to_owned(),
                });
            } else {
                blocks.push(MarkdownBlock::ExternalImage { alt, url: dest });
            }
            continue;
        }

        if let Some(item) = list_item_of(line) {
            flush_paragraph!();
            if let MarkdownBlock::ListItem { text, .. } = &item {
                check_links(text, lineno)?;
            }
            blocks.push(item);
            continue;
        }

        check_links(line, lineno)?;
        paragraph.push(line.to_owned());
    }
    flush_paragraph!();

    if blocks.is_empty() {
        return Err(MarkdownError::EmptyDocument);
    }
    Ok(MarkdownDoc { blocks })
}

/// Render a [`MarkdownDoc`] back to the supported Markdown subset.
pub fn render_markdown(doc: &MarkdownDoc) -> Result<String, MarkdownError> {
    if doc.blocks.is_empty() {
        return Err(MarkdownError::EmptyDocument);
    }
    let mut sections: Vec<String> = Vec::new();
    let mut list_run: Vec<String> = Vec::new();
    macro_rules! flush_list {
        () => {
            if !list_run.is_empty() {
                sections.push(list_run.join("\n"));
                list_run.clear();
            }
        };
    }
    for block in &doc.blocks {
        match block {
            MarkdownBlock::Heading { level, text } => {
                if !(1..=6).contains(level) {
                    return Err(MarkdownError::InvalidHeading { line: 0 });
                }
                flush_list!();
                sections.push(format!("{} {}", "#".repeat(*level as usize), text));
            }
            MarkdownBlock::Paragraph { text } => {
                flush_list!();
                sections.push(text.clone());
            }
            MarkdownBlock::ListItem {
                ordered,
                index,
                depth,
                text,
            } => {
                let marker = if *ordered {
                    format!("{}. ", (*index).max(1))
                } else {
                    "- ".to_owned()
                };
                list_run.push(format!("{}{}{}", "  ".repeat(*depth), marker, text));
            }
            MarkdownBlock::Code { language, text } => {
                flush_list!();
                let lang = language.as_deref().unwrap_or("");
                sections.push(format!("```{lang}\n{text}\n```"));
            }
            MarkdownBlock::Formula { text } => {
                flush_list!();
                sections.push(format!("$$\n{text}\n$$"));
            }
            MarkdownBlock::Image { alt, asset_hash } => {
                flush_list!();
                sections.push(format!("![{alt}]({ASSET_SCHEME}{asset_hash})"));
            }
            MarkdownBlock::ExternalImage { alt, url } => {
                flush_list!();
                sections.push(format!("![{alt}]({url})"));
            }
        }
    }
    flush_list!();
    Ok(format!("{}\n", sections.join("\n\n")))
}

fn paragraph_block(text: String) -> ContentBlock {
    ContentBlock {
        id: graphite_notes::BlockId::new(),
        kind: BlockKind::Paragraph,
        text,
        asset: None,
    }
}

/// Map a parsed document onto composite blocks. `resolve_asset` turns a
/// `graphite-asset:<hash>` destination into the stored [`AssetRef`].
/// External images are rejected here: the caller must store the bytes and
/// rewrite the destination to `graphite-asset:<hash>` first.
pub fn markdown_to_composite(
    doc: &MarkdownDoc,
    mut resolve_asset: impl FnMut(&str) -> Option<AssetRef>,
) -> Result<CompositeBlocks, MarkdownError> {
    if doc.blocks.is_empty() {
        return Err(MarkdownError::EmptyDocument);
    }
    let mut blocks = CompositeBlocks::default();
    for block in &doc.blocks {
        match block {
            MarkdownBlock::Heading { level, text } => {
                blocks.blocks.push(paragraph_block(format!(
                    "{} {}",
                    "#".repeat(*level as usize),
                    text
                )));
            }
            MarkdownBlock::Paragraph { text } => {
                blocks.blocks.push(paragraph_block(text.clone()));
            }
            MarkdownBlock::ListItem {
                ordered,
                index,
                depth,
                text,
            } => {
                let marker = if *ordered {
                    format!("{}. ", (*index).max(1))
                } else {
                    "- ".to_owned()
                };
                blocks.blocks.push(paragraph_block(format!(
                    "{}{}{text}",
                    "  ".repeat(*depth),
                    marker
                )));
            }
            MarkdownBlock::Code { text, .. } => {
                blocks.append_code(text.clone());
            }
            MarkdownBlock::Formula { text } => {
                blocks.append(BlockKind::Formula, text.clone());
            }
            MarkdownBlock::Image { alt, asset_hash } => {
                let asset =
                    resolve_asset(asset_hash).ok_or_else(|| MarkdownError::UnresolvedAsset {
                        hash: asset_hash.clone(),
                    })?;
                let id = blocks.append_image(asset);
                blocks.set_block_text(id, alt.clone()).map_err(|_| {
                    MarkdownError::UnresolvedAsset {
                        hash: asset_hash.clone(),
                    }
                })?;
            }
            MarkdownBlock::ExternalImage { url, .. } => {
                return Err(MarkdownError::ExternalImageWithoutAsset { url: url.clone() });
            }
        }
    }
    blocks
        .validate()
        .map_err(|_| MarkdownError::EmptyDocument)?;
    Ok(blocks)
}

/// Inverse of [`markdown_to_composite`]: decode the heading/list paragraph
/// encoding and turn media blocks back into asset image lines.
pub fn composite_to_markdown(blocks: &CompositeBlocks) -> Result<MarkdownDoc, MarkdownError> {
    blocks
        .validate()
        .map_err(|_| MarkdownError::EmptyDocument)?;
    let mut out: Vec<MarkdownBlock> = Vec::new();
    for (index, block) in blocks.blocks.iter().enumerate() {
        match block.kind {
            BlockKind::Code => out.push(MarkdownBlock::Code {
                language: None,
                text: block.text.clone(),
            }),
            BlockKind::Formula => out.push(MarkdownBlock::Formula {
                text: block.text.clone(),
            }),
            BlockKind::Image | BlockKind::Video | BlockKind::Audio => {
                let asset = block
                    .asset
                    .as_ref()
                    .ok_or(MarkdownError::MissingAsset { block_index: index })?;
                out.push(MarkdownBlock::Image {
                    alt: block.text.clone(),
                    asset_hash: asset.hash.clone(),
                });
            }
            BlockKind::Paragraph => {
                let text = &block.text;
                if let Some(heading) = heading_of(text) {
                    match heading {
                        Ok(parsed) => out.push(parsed),
                        Err(_) => out.push(MarkdownBlock::Paragraph { text: text.clone() }),
                    }
                } else if let Some(item) = list_item_of(text) {
                    out.push(item);
                } else {
                    out.push(MarkdownBlock::Paragraph { text: text.clone() });
                }
            }
        }
    }
    if out.is_empty() {
        return Err(MarkdownError::EmptyDocument);
    }
    Ok(MarkdownDoc { blocks: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(hash: &str) -> AssetRef {
        AssetRef {
            hash: hash.into(),
            mime: "image/png".into(),
        }
    }

    const SAMPLE: &str = "# 计划\n\n正文含 [链接](https://example.com/a)。\n\n## 第一节\n\n- 甲\n- 乙\n  - 乙一\n\n1. 一\n2. 二\n\n```rust\nfn main() {}\n```\n\n$$\na^2+b^2=c^2\n$$\n\n![示意图](graphite-asset:deadbeef)\n";

    #[test]
    fn markdown_round_trip_preserves_semantics() {
        let doc = parse_markdown(SAMPLE).unwrap();
        assert_eq!(document_title(&doc), Some("计划"));
        let rendered = render_markdown(&doc).unwrap();
        let reparsed = parse_markdown(&rendered).unwrap();
        assert_eq!(reparsed, doc);
    }

    #[test]
    fn composite_round_trip_preserves_headings_lists_links_and_assets() {
        let doc = parse_markdown(SAMPLE).unwrap();
        let blocks =
            markdown_to_composite(&doc, |hash| (hash == "deadbeef").then(|| asset(hash))).unwrap();
        blocks.validate().unwrap();
        let back = composite_to_markdown(&blocks).unwrap();
        // Code fence language is exchange-only; everything else survives.
        let expected_language_free = MarkdownDoc {
            blocks: doc
                .blocks
                .iter()
                .map(|b| match b {
                    MarkdownBlock::Code { text, .. } => MarkdownBlock::Code {
                        language: None,
                        text: text.clone(),
                    },
                    other => other.clone(),
                })
                .collect(),
        };
        assert_eq!(back, expected_language_free);
        assert_eq!(back.title(), Some("计划"));
        let image = back.blocks.iter().find_map(|b| match b {
            MarkdownBlock::Image { alt, asset_hash } => Some((alt.as_str(), asset_hash.as_str())),
            _ => None,
        });
        assert_eq!(image, Some(("示意图", "deadbeef")));
    }

    #[test]
    fn empty_and_malformed_inputs_fail_explicitly() {
        assert_eq!(parse_markdown(""), Err(MarkdownError::EmptyDocument));
        assert_eq!(parse_markdown("  \n\n"), Err(MarkdownError::EmptyDocument));
        assert_eq!(
            parse_markdown("# 标题\n\n```rust\nfn main() {}\n"),
            Err(MarkdownError::UnclosedFence { line: 3 })
        );
        assert_eq!(
            parse_markdown("$$\nx\n"),
            Err(MarkdownError::UnclosedFence { line: 1 })
        );
        assert_eq!(
            parse_markdown("####### 七级\n"),
            Err(MarkdownError::InvalidHeading { line: 1 })
        );
        assert_eq!(
            parse_markdown("# \n"),
            Err(MarkdownError::InvalidHeading { line: 1 })
        );
        assert_eq!(
            parse_markdown("坏 [链接](https://example.com\n"),
            Err(MarkdownError::MalformedLink { line: 1 })
        );
        assert_eq!(
            parse_markdown("![图](graphite-asset:)\n"),
            Err(MarkdownError::MalformedLink { line: 1 })
        );
    }

    #[test]
    fn unresolved_or_external_assets_fail_instead_of_dropping() {
        let doc = parse_markdown("![图](graphite-asset:missing)\n").unwrap();
        assert_eq!(
            markdown_to_composite(&doc, |_| None),
            Err(MarkdownError::UnresolvedAsset {
                hash: "missing".into()
            })
        );
        let external = parse_markdown("![图](https://example.com/x.png)\n").unwrap();
        assert_eq!(
            markdown_to_composite(&external, |_| None),
            Err(MarkdownError::ExternalImageWithoutAsset {
                url: "https://example.com/x.png".into()
            })
        );
        // The exchange model itself keeps the external reference intact.
        assert_eq!(
            render_markdown(&external).unwrap(),
            "![图](https://example.com/x.png)\n"
        );
    }

    #[test]
    fn empty_composite_export_fails_explicitly() {
        assert_eq!(
            composite_to_markdown(&CompositeBlocks::default()),
            Err(MarkdownError::EmptyDocument)
        );
        assert_eq!(
            render_markdown(&MarkdownDoc::default()),
            Err(MarkdownError::EmptyDocument)
        );
    }
}
