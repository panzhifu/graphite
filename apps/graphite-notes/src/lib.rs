mod blocks;
#[cfg(test)]
mod tests;

pub use blocks::{BlockId, BlockKind, CompositeBlocks, CompositeError, ContentBlock};
use pg_model::{Document, KindId, Node, NodeContent, NodeFlags, NodeId, ResolvedCommand};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const COMPOSITE_KIND: KindId = KindId::from_u128(10);
pub const SIMPLE_NOTE_KIND: KindId = KindId::from_u128(11);
pub const NOTE_VERSION: u32 = 1;
pub const NOTE_TITLE: &str = "note.title";
pub const NOTE_BODY: &str = "note.body";
pub const NOTE_PRIORITY: &str = "note.priority";
pub const PARAGRAPH_KEY: &str = "composite.paragraph";
pub const FORMULA_KEY: &str = "composite.formula";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SimpleNote {
    title: String,
}

fn decode<T: DeserializeOwned>(content: &NodeContent) -> Option<T> {
    if content.version != NOTE_VERSION {
        return None;
    }
    serde_json::from_slice(&content.data).ok()
}

fn encode(value: &impl Serialize) -> Option<NodeContent> {
    Some(NodeContent {
        version: NOTE_VERSION,
        data: serde_json::to_vec(value).ok()?,
    })
}

pub fn is_note(kind: KindId) -> bool {
    matches!(kind, SIMPLE_NOTE_KIND | COMPOSITE_KIND)
}

pub fn blocks_of(node: &Node) -> Option<CompositeBlocks> {
    CompositeBlocks::read(node)
}

pub fn editable(node: &Node) -> bool {
    match node.kind {
        SIMPLE_NOTE_KIND => decode::<SimpleNote>(&node.content).is_some(),
        COMPOSITE_KIND => blocks_of(node).is_some(),
        _ => false,
    }
}

pub fn initial_content(kind: KindId, title: &str) -> Option<NodeContent> {
    match kind {
        SIMPLE_NOTE_KIND => encode(&SimpleNote {
            title: title.into(),
        }),
        COMPOSITE_KIND => CompositeBlocks {
            title: title.into(),
            ..CompositeBlocks::with_defaults()
        }
        .content(),
        _ => None,
    }
}

pub fn initial_command(id: NodeId, kind: KindId, title: &str) -> Option<ResolvedCommand> {
    Some(ResolvedCommand::SetNodeContent {
        id,
        content: initial_content(kind, title)?,
        expected_version: 0,
    })
}

pub fn title(node: &Node) -> Option<String> {
    field(node, NOTE_TITLE)
}

pub fn searchable_text(node: &Node) -> Option<String> {
    if node.kind == COMPOSITE_KIND {
        Some(blocks_of(node)?.searchable_text())
    } else {
        title(node)
    }
}

fn field_mut<'a>(blocks: &'a mut CompositeBlocks, key: &str) -> Option<&'a mut String> {
    let kind = match key {
        NOTE_TITLE => return Some(&mut blocks.title),
        NOTE_BODY => return Some(&mut blocks.body),
        NOTE_PRIORITY => return Some(&mut blocks.priority),
        PARAGRAPH_KEY => BlockKind::Paragraph,
        FORMULA_KEY => BlockKind::Formula,
        _ => return None,
    };
    Some(
        &mut blocks
            .blocks
            .iter_mut()
            .find(|block| block.kind == kind)?
            .text,
    )
}

pub fn field(node: &Node, key: &str) -> Option<String> {
    if node.kind == SIMPLE_NOTE_KIND && key == NOTE_TITLE {
        return Some(decode::<SimpleNote>(&node.content)?.title);
    }
    let mut blocks = blocks_of(node)?;
    Some(std::mem::take(field_mut(&mut blocks, key)?))
}

pub fn set_title(node: &Node, text: &str) -> Option<NodeContent> {
    if node.kind == SIMPLE_NOTE_KIND {
        decode::<SimpleNote>(&node.content)?;
        return encode(&SimpleNote { title: text.into() });
    }
    let mut blocks = blocks_of(node)?;
    blocks.title = text.into();
    blocks.content()
}

fn write_content(doc: &Document, id: NodeId, content: NodeContent) -> Option<ResolvedCommand> {
    let node = doc.nodes().get(id)?;
    if node.flags.contains(NodeFlags::LOCKED) || node.content == content {
        return None;
    }
    Some(ResolvedCommand::SetNodeContent {
        id,
        content,
        expected_version: doc.version_of(id),
    })
}

pub fn edit_field(doc: &Document, id: NodeId, key: &str, value: &str) -> Option<ResolvedCommand> {
    let node = doc.nodes().get(id)?;
    if key == NOTE_TITLE {
        return write_content(doc, id, set_title(node, value)?);
    }
    let mut blocks = blocks_of(node)?;
    *field_mut(&mut blocks, key)? = value.into();
    write_content(doc, id, blocks.content()?)
}

pub fn remove_block(doc: &Document, id: NodeId, block: BlockId) -> Option<ResolvedCommand> {
    let mut blocks = blocks_of(doc.nodes().get(id)?)?;
    blocks.remove(block).ok()?;
    blocks.write_command(doc, id)
}
