//! Composite note blocks stored in a single versioned node attribute.
//!
//! A composite node holds an ordered list of typed blocks: paragraph text,
//! formula source, code, and image, video or audio references. The list and
//! each block's text live under [`BLOCKS_KEY`] as JSON, so every edit is one
//! [`ResolvedCommand::SetAttribute`]: undoable, persisted with the existing
//! snapshot format and visible to plugins through `NodeView::attributes`.
//!
//! A media block references bytes in the document
//! [`AssetStore`](crate::AssetStore) by [`AssetRef`]; the bytes never enter
//! the block list. Schema version 1 holds
//! paragraph and formula blocks only, so a payload is upgraded to version 2
//! when its first code or media block is appended. Earlier builds reject
//! version 2 instead of misreading or silently rewriting it.
//!
//! Blocks are content, not graph structure. A block has no `NodeId`, never
//! enters `Node::parent`/`children`, and never participates in edges or group
//! containers.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AssetRef, AttrValue, AttributeTarget, Attributes, KindId, Node, NodeId, NodePayload,
    ResolvedCommand,
};

/// Stable node kind for a composite note container.
pub const COMPOSITE_KIND: KindId = KindId::from_u128(10);

/// Attribute key holding the JSON-encoded block list.
pub const BLOCKS_KEY: &str = "graphite.composite.blocks";

/// Highest block schema this build reads or writes. Version 2 adds code and
/// media (image / video / audio) blocks; payloads written at version 1 still
/// load.
pub const BLOCKS_VERSION: u32 = 2;

/// Schema version of a payload holding only paragraph and formula blocks.
/// New nodes stay here so earlier builds keep reading them; appending a code
/// or media block upgrades the payload to [`BLOCKS_VERSION`].
const TEXT_ONLY_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlockId(Uuid);

impl BlockId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }

    pub const fn get(self) -> Uuid {
        self.0
    }
}

impl Default for BlockId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Block kinds understood by this schema version.
///
/// Unknown kinds fail JSON parsing, so a node written by a newer build is
/// reported as unsupported and never rewritten by this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Paragraph,
    Formula,
    Code,
    Image,
    Video,
    Audio,
}

impl BlockKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paragraph => "paragraph",
            Self::Formula => "formula",
            Self::Code => "code",
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }

    /// Whether the block shows bytes from the document asset store.
    pub fn is_media(self) -> bool {
        matches!(self, Self::Image | Self::Video | Self::Audio)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentBlock {
    pub id: BlockId,
    pub kind: BlockKind,
    #[serde(default)]
    pub text: String,
    /// Bytes shown by an image or video block. Present exactly on those kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeBlocks {
    #[serde(default = "current_version")]
    pub version: u32,
    #[serde(default)]
    pub blocks: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositeError {
    UnsupportedVersion(u32),
    DuplicateBlock(BlockId),
    UnknownBlock(BlockId),
    /// A media block without an asset, or a text block carrying one.
    AssetMismatch(BlockId),
}

impl std::fmt::Display for CompositeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported composite blocks version: {version}")
            }
            Self::DuplicateBlock(id) => write!(f, "duplicate block id: {id}"),
            Self::UnknownBlock(id) => write!(f, "unknown block id: {id}"),
            Self::AssetMismatch(id) => write!(f, "asset mismatch for block: {id}"),
        }
    }
}

impl std::error::Error for CompositeError {}

impl pg_error::StructuredError for CompositeError {
    fn code(&self) -> pg_error::ErrorCode {
        match self {
            Self::UnsupportedVersion(_) => pg_error::ErrorCode::ProjectVersionUnsupported,
            Self::DuplicateBlock(_) | Self::UnknownBlock(_) | Self::AssetMismatch(_) => {
                pg_error::ErrorCode::InvalidArgument
            }
        }
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let mut fields = std::collections::BTreeMap::new();
        match self {
            Self::UnsupportedVersion(version) => {
                fields.insert("version".into(), version.to_string());
            }
            Self::DuplicateBlock(id) | Self::UnknownBlock(id) | Self::AssetMismatch(id) => {
                fields.insert("block".into(), id.to_string());
            }
        }
        fields
    }
}

impl From<CompositeError> for pg_error::AppError {
    fn from(error: CompositeError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

fn current_version() -> u32 {
    BLOCKS_VERSION
}

impl NodePayload for CompositeBlocks {
    const KIND: KindId = crate::NOTE_KIND;
    const KEY: &'static str = BLOCKS_KEY;
    const VERSION: u32 = BLOCKS_VERSION;
    fn schema_version(&self) -> u32 {
        self.version
    }
    fn version_ok(&self) -> bool {
        (TEXT_ONLY_VERSION..=BLOCKS_VERSION).contains(&self.version)
    }
}

impl Default for CompositeBlocks {
    fn default() -> Self {
        Self {
            version: BLOCKS_VERSION,
            blocks: Vec::new(),
        }
    }
}

impl CompositeBlocks {
    /// Block list written to newly created composite nodes: an editable
    /// paragraph plus an empty formula block ready for source input.
    pub fn with_defaults() -> Self {
        let mut blocks = Self {
            version: TEXT_ONLY_VERSION,
            blocks: Vec::new(),
        };
        blocks.append(BlockKind::Paragraph, "");
        blocks.append(BlockKind::Formula, "");
        blocks
    }

    pub fn to_json(&self) -> String {
        self.encode().unwrap_or_else(|_| "{}".to_owned())
    }

    /// Parse and validate; `None` means malformed, unsupported or unknown.
    pub fn from_json(value: &str) -> Option<Self> {
        let blocks = Self::decode(value).ok()?;
        blocks.validate().ok()?;
        Some(blocks)
    }

    pub fn from_attributes(attributes: &Attributes) -> Option<Self> {
        attributes
            .get(BLOCKS_KEY)
            .and_then(AttrValue::as_str)
            .and_then(Self::from_json)
    }

    pub fn write_to_attributes(&self, attributes: &mut Attributes) {
        attributes.insert(BLOCKS_KEY, AttrValue::Str(self.to_json()));
    }

    pub fn validate(&self) -> Result<(), CompositeError> {
        if !self.version_ok() {
            return Err(CompositeError::UnsupportedVersion(self.version));
        }
        let mut seen = Vec::with_capacity(self.blocks.len());
        for block in &self.blocks {
            if seen.contains(&block.id) {
                return Err(CompositeError::DuplicateBlock(block.id));
            }
            seen.push(block.id);
            if block.asset.is_some() != block.kind.is_media() {
                return Err(CompositeError::AssetMismatch(block.id));
            }
        }
        Ok(())
    }

    pub fn block(&self, id: BlockId) -> Option<&ContentBlock> {
        self.blocks.iter().find(|block| block.id == id)
    }

    /// Image and video blocks in list order.
    pub fn media(&self) -> impl Iterator<Item = &ContentBlock> {
        self.blocks.iter().filter(|block| block.kind.is_media())
    }

    pub fn append(&mut self, kind: BlockKind, text: impl Into<String>) -> BlockId {
        self.insert(self.blocks.len(), kind, text)
    }

    pub fn insert(&mut self, index: usize, kind: BlockKind, text: impl Into<String>) -> BlockId {
        let id = BlockId::new();
        let index = index.min(self.blocks.len());
        self.blocks.insert(
            index,
            ContentBlock {
                id,
                kind,
                text: text.into(),
                asset: None,
            },
        );
        id
    }

    /// Append an image block showing `asset`.
    pub fn append_image(&mut self, asset: AssetRef) -> BlockId {
        self.append_media(BlockKind::Image, asset)
    }

    /// Append a video block referencing `asset`.
    pub fn append_video(&mut self, asset: AssetRef) -> BlockId {
        self.append_media(BlockKind::Video, asset)
    }

    /// Append an audio block referencing `asset`.
    pub fn append_audio(&mut self, asset: AssetRef) -> BlockId {
        self.append_media(BlockKind::Audio, asset)
    }

    /// Append a code block with the given source text. Code is new in schema
    /// version 2, so appending upgrades the payload like media blocks do.
    pub fn append_code(&mut self, text: impl Into<String>) -> BlockId {
        let id = BlockId::new();
        self.version = BLOCKS_VERSION;
        self.blocks.push(ContentBlock {
            id,
            kind: BlockKind::Code,
            text: text.into(),
            asset: None,
        });
        id
    }

    fn append_media(&mut self, kind: BlockKind, asset: AssetRef) -> BlockId {
        let id = BlockId::new();
        self.version = BLOCKS_VERSION;
        self.blocks.push(ContentBlock {
            id,
            kind,
            text: String::new(),
            asset: Some(asset),
        });
        id
    }

    pub fn remove(&mut self, id: BlockId) -> Result<ContentBlock, CompositeError> {
        let index = self
            .blocks
            .iter()
            .position(|block| block.id == id)
            .ok_or(CompositeError::UnknownBlock(id))?;
        Ok(self.blocks.remove(index))
    }

    pub fn set_block_text(
        &mut self,
        id: BlockId,
        text: impl Into<String>,
    ) -> Result<(), CompositeError> {
        let block = self
            .blocks
            .iter_mut()
            .find(|block| block.id == id)
            .ok_or(CompositeError::UnknownBlock(id))?;
        block.text = text.into();
        Ok(())
    }

    /// Show different bytes in a media block, keeping its kind and position.
    pub fn set_block_asset(&mut self, id: BlockId, asset: AssetRef) -> Result<(), CompositeError> {
        let block = self
            .blocks
            .iter_mut()
            .find(|block| block.id == id)
            .ok_or(CompositeError::UnknownBlock(id))?;
        if !block.kind.is_media() {
            return Err(CompositeError::AssetMismatch(id));
        }
        block.asset = Some(asset);
        Ok(())
    }

    /// Concatenated block text in document order; used by canvas search.
    pub fn searchable_text(&self) -> String {
        self.blocks
            .iter()
            .map(|block| block.text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Single command that stores this list on `node`.
    pub fn command(&self, node: NodeId) -> ResolvedCommand {
        ResolvedCommand::SetAttribute {
            target: AttributeTarget::Node(node),
            key: BLOCKS_KEY.to_owned(),
            value: AttrValue::Str(self.to_json()),
        }
    }
}

/// Read the block list from a node, if it is a valid composite payload.
pub fn blocks_of(node: &Node) -> Option<CompositeBlocks> {
    CompositeBlocks::from_attributes(&node.attributes)
}

pub fn is_composite(node: &Node) -> bool {
    node.attributes.get(BLOCKS_KEY).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ActorId, Command, Decision, Document, DocumentId, EventId, Policy, Principal,
        PrincipalKind, Revision, Transaction, TransactionId, Transform2D,
    };

    fn document() -> Document {
        let mut doc = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        doc.register_principal(principal);
        doc.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![
                crate::Action::Create,
                crate::Action::Write,
                crate::Action::Delete,
            ],
        });
        doc
    }

    fn add_node(doc: &mut Document, id: NodeId) {
        let actor = ActorId::from_u128(1);
        let tx = TransactionId::from_u128(2);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(1, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id,
                    kind: COMPOSITE_KIND,
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 320.0, 180.0),
                },
            )],
        ))
        .unwrap();
    }

    #[test]
    fn defaults_create_two_distinct_blocks() {
        let blocks = CompositeBlocks::with_defaults();
        assert_eq!(blocks.version, TEXT_ONLY_VERSION);
        assert_eq!(blocks.blocks.len(), 2);
        assert_eq!(blocks.blocks[0].kind, BlockKind::Paragraph);
        assert_eq!(blocks.blocks[1].kind, BlockKind::Formula);
        assert_ne!(blocks.blocks[0].id, blocks.blocks[1].id);
        blocks.validate().unwrap();
    }

    #[test]
    fn json_round_trip_preserves_order_kinds_and_text() {
        let mut blocks = CompositeBlocks::with_defaults();
        let paragraph = blocks.blocks[0].id;
        let formula = blocks.blocks[1].id;
        blocks.set_block_text(paragraph, "面积公式").unwrap();
        blocks.set_block_text(formula, r"\frac{1}{2} b h").unwrap();

        let parsed = CompositeBlocks::from_json(&blocks.to_json()).unwrap();
        assert_eq!(parsed, blocks);
        assert_eq!(parsed.blocks[0].id, paragraph);
        assert_eq!(parsed.blocks[1].id, formula);
        assert_eq!(parsed.blocks[1].kind, BlockKind::Formula);
        assert_eq!(parsed.searchable_text(), "面积公式\n\\frac{1}{2} b h");
    }

    #[test]
    fn unsupported_version_and_unknown_kinds_are_rejected() {
        assert_eq!(
            CompositeBlocks::from_json(r#"{"version":99,"blocks":[]}"#),
            None
        );
        assert_eq!(
            CompositeBlocks::from_json(
                r#"{"version":1,"blocks":[{"id":"01890000-0000-7000-8000-000000000001","kind":"table","text":""}]}"#
            ),
            None
        );
    }

    #[test]
    fn duplicate_block_ids_are_rejected() {
        let id = BlockId::from_u128(42);
        let blocks = CompositeBlocks {
            version: BLOCKS_VERSION,
            blocks: vec![
                ContentBlock {
                    id,
                    kind: BlockKind::Paragraph,
                    text: String::new(),
                    asset: None,
                },
                ContentBlock {
                    id,
                    kind: BlockKind::Formula,
                    text: String::new(),
                    asset: None,
                },
            ],
        };
        assert_eq!(blocks.validate(), Err(CompositeError::DuplicateBlock(id)));
    }

    #[test]
    fn editing_one_block_leaves_the_other_untouched() {
        let mut blocks = CompositeBlocks::with_defaults();
        let paragraph = blocks.blocks[0].id;
        let formula = blocks.blocks[1].id;
        blocks.set_block_text(paragraph, "first").unwrap();
        blocks.set_block_text(formula, "x^2").unwrap();
        blocks.set_block_text(paragraph, "second").unwrap();

        assert_eq!(blocks.block(paragraph).unwrap().text, "second");
        assert_eq!(blocks.block(formula).unwrap().text, "x^2");
        assert_eq!(
            blocks.set_block_text(BlockId::from_u128(7), "x"),
            Err(CompositeError::UnknownBlock(BlockId::from_u128(7)))
        );
    }

    #[test]
    fn block_attribute_round_trips_through_a_document() {
        let mut doc = document();
        let id = NodeId::from_u128(10);
        add_node(&mut doc, id);

        let mut blocks = CompositeBlocks::with_defaults();
        let paragraph = blocks.blocks[0].id;
        blocks.set_block_text(paragraph, "勾股定理").unwrap();
        assert!(!is_composite(doc.nodes().get(id).unwrap()));

        let actor = ActorId::from_u128(1);
        let tx = TransactionId::from_u128(3);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(2, actor),
                vec![],
                blocks.command(id),
            )],
        ))
        .unwrap();

        assert!(is_composite(doc.nodes().get(id).unwrap()));
        let stored = blocks_of(doc.nodes().get(id).unwrap()).unwrap();
        assert_eq!(stored, blocks);
        assert_eq!(stored.blocks[0].text, "勾股定理");
        assert_eq!(stored.block(paragraph).unwrap().kind, BlockKind::Paragraph);
    }

    fn asset(hash: &str) -> AssetRef {
        AssetRef {
            hash: hash.into(),
            mime: "image/png".into(),
        }
    }

    #[test]
    fn media_blocks_round_trip_and_upgrade_the_schema_version() {
        let mut blocks = CompositeBlocks::with_defaults();
        let image = blocks.append_image(asset("deadbeef"));
        let video = blocks.append_video(AssetRef {
            hash: "cafebabe".into(),
            mime: "video/mp4".into(),
        });
        let audio = blocks.append_audio(AssetRef {
            hash: "0123456".into(),
            mime: "audio/mpeg".into(),
        });
        assert_eq!(blocks.version, BLOCKS_VERSION);
        assert_eq!(blocks.media().count(), 3);
        assert_eq!(
            blocks.media().map(|block| block.kind).collect::<Vec<_>>(),
            [BlockKind::Image, BlockKind::Video, BlockKind::Audio]
        );

        let parsed = CompositeBlocks::from_json(&blocks.to_json()).unwrap();
        assert_eq!(parsed, blocks);
        assert_eq!(parsed.block(image).unwrap().asset, Some(asset("deadbeef")));
        assert_eq!(
            parsed
                .block(video)
                .unwrap()
                .asset
                .as_ref()
                .map(|a| a.mime.as_str()),
            Some("video/mp4")
        );
        assert!(parsed.block(audio).unwrap().kind.is_media());
        // Text blocks keep their position and never serialize an empty asset.
        assert_eq!(parsed.blocks[0].kind, BlockKind::Paragraph);
        assert_eq!(parsed.blocks[0].asset, None);
        assert_eq!(parsed.searchable_text(), "");
    }

    #[test]
    fn version_one_payloads_still_load_and_validate() {
        let v1 = r#"{"version":1,"blocks":[
            {"id":"01890000-0000-7000-8000-000000000001","kind":"paragraph","text":"勾股定理"},
            {"id":"01890000-0000-7000-8000-000000000002","kind":"formula","text":"a^2"}]}"#;
        let parsed = CompositeBlocks::from_json(v1).unwrap();
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.blocks.len(), 2);
        assert_eq!(parsed.searchable_text(), "勾股定理\na^2");
        // Editing text keeps the text-only payload at version 1.
        let mut blocks = parsed;
        blocks
            .set_block_text(blocks.blocks[0].id, " edited")
            .unwrap();
        assert_eq!(blocks.version, 1);
        assert_eq!(
            CompositeBlocks::from_json(&blocks.to_json()).unwrap(),
            blocks
        );
    }

    #[test]
    fn asset_fields_must_match_the_block_kind() {
        let mut blocks = CompositeBlocks::with_defaults();
        assert_eq!(
            blocks.set_block_asset(blocks.blocks[0].id, asset("abc")),
            Err(CompositeError::AssetMismatch(blocks.blocks[0].id))
        );
        let missing_asset = r#"{"version":2,"blocks":[
            {"id":"01890000-0000-7000-8000-000000000003","kind":"image","text":""}]}"#;
        assert_eq!(CompositeBlocks::from_json(missing_asset), None);
        let text_with_asset = r#"{"version":1,"blocks":[
            {"id":"01890000-0000-7000-8000-000000000004","kind":"paragraph","text":"",
             "asset":{"hash":"abc","mime":"image/png"}}]}"#;
        assert_eq!(CompositeBlocks::from_json(text_with_asset), None);
    }

    #[test]
    fn replacing_bytes_and_removing_media_keep_the_rest() {
        let mut blocks = CompositeBlocks::with_defaults();
        let image = blocks.append_image(asset("first"));
        let code = blocks.append_code("fn main() {}");
        assert_eq!(blocks.version, BLOCKS_VERSION);
        blocks
            .set_block_asset(
                image,
                AssetRef {
                    hash: "second".into(),
                    mime: "image/webp".into(),
                },
            )
            .unwrap();
        assert_eq!(
            blocks
                .block(image)
                .unwrap()
                .asset
                .as_ref()
                .map(|a| a.hash.as_str()),
            Some("second")
        );
        assert_eq!(blocks.block(code).unwrap().text, "fn main() {}");
        blocks.remove(image).unwrap();
        assert_eq!(blocks.media().count(), 0);
        assert_eq!(blocks.block(code).unwrap().text, "fn main() {}");
        assert_eq!(
            blocks.set_block_asset(image, asset("gone")),
            Err(CompositeError::UnknownBlock(image))
        );
    }
}
