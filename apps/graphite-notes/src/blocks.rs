use super::{COMPOSITE_KIND, decode, encode, write_content};
use pg_model::{AssetRef, Document, Node, NodeContent, NodeId, ResolvedCommand};
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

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

    pub fn is_media(self) -> bool {
        matches!(self, Self::Image | Self::Video | Self::Audio)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentBlock {
    pub id: BlockId,
    pub kind: BlockKind,
    pub text: String,

    #[serde(
        default,
        deserialize_with = "read_asset",
        skip_serializing_if = "Option::is_none"
    )]
    pub asset: Option<AssetRef>,
}

fn read_asset<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AssetRef>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reference {
        hash: String,
        mime: String,
    }
    Ok(
        Option::<Reference>::deserialize(deserializer)?.map(|r| AssetRef {
            hash: r.hash,
            mime: r.mime,
        }),
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeBlocks {
    pub title: String,
    pub body: String,
    pub priority: String,
    pub blocks: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositeError {
    DuplicateBlock(BlockId),
    UnknownBlock(BlockId),
    AssetMismatch(BlockId),
}

impl std::fmt::Display for CompositeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateBlock(id) => write!(f, "duplicate block id: {id}"),
            Self::UnknownBlock(id) => write!(f, "unknown block id: {id}"),
            Self::AssetMismatch(id) => write!(f, "asset mismatch for block: {id}"),
        }
    }
}

impl std::error::Error for CompositeError {}

impl pg_error::StructuredError for CompositeError {
    fn code(&self) -> pg_error::ErrorCode {
        pg_error::ErrorCode::InvalidArgument
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let id = match self {
            Self::DuplicateBlock(id) | Self::UnknownBlock(id) | Self::AssetMismatch(id) => id,
        };
        [("block".into(), id.to_string())].into()
    }
}

impl From<CompositeError> for pg_error::AppError {
    fn from(error: CompositeError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

impl CompositeBlocks {
    pub fn with_defaults() -> Self {
        let mut blocks = Self::default();
        blocks.append(BlockKind::Paragraph, "");
        blocks.append(BlockKind::Formula, "");
        blocks
    }

    pub fn read(node: &Node) -> Option<Self> {
        if node.kind != COMPOSITE_KIND {
            return None;
        }
        let blocks: Self = decode(&node.content)?;
        blocks.validate().ok()?;
        Some(blocks)
    }

    pub fn content(&self) -> Option<NodeContent> {
        self.validate().ok()?;
        encode(self)
    }

    pub fn write_command(&self, document: &Document, id: NodeId) -> Option<ResolvedCommand> {
        let node = document.nodes().get(id)?;
        if Self::read(node)? == *self {
            return None;
        }
        write_content(document, id, self.content()?)
    }

    pub fn validate(&self) -> Result<(), CompositeError> {
        let mut seen = std::collections::HashSet::with_capacity(self.blocks.len());
        for block in &self.blocks {
            if !seen.insert(block.id) {
                return Err(CompositeError::DuplicateBlock(block.id));
            }
            if block.asset.is_some() != block.kind.is_media() {
                return Err(CompositeError::AssetMismatch(block.id));
            }
        }
        Ok(())
    }

    pub fn block(&self, id: BlockId) -> Option<&ContentBlock> {
        self.blocks.iter().find(|block| block.id == id)
    }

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

    pub fn append_image(&mut self, asset: AssetRef) -> BlockId {
        self.append_media(BlockKind::Image, asset)
    }

    pub fn append_video(&mut self, asset: AssetRef) -> BlockId {
        self.append_media(BlockKind::Video, asset)
    }

    pub fn append_audio(&mut self, asset: AssetRef) -> BlockId {
        self.append_media(BlockKind::Audio, asset)
    }

    pub fn append_code(&mut self, text: impl Into<String>) -> BlockId {
        self.append(BlockKind::Code, text)
    }

    fn append_media(&mut self, kind: BlockKind, asset: AssetRef) -> BlockId {
        let id = BlockId::new();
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

    pub fn searchable_text(&self) -> String {
        [self.title.as_str(), self.body.as_str()]
            .into_iter()
            .chain(self.blocks.iter().map(|block| block.text.as_str()))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
