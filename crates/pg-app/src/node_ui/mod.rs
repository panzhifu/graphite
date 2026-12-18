//! Built-in node panels. Row coordinates are in local world units.
mod composite;
mod editor;
mod layout;
mod note;
pub(crate) use composite::{CODE_KEY, FORMULA_KEY, PARAGRAPH_KEY, composite_panel};
pub(crate) use layout::View;
use layout::{Cell, Length};
pub(crate) use note::{NOTE, note_panel};
mod number;
mod paint;
pub(crate) use number::{Number, SliderDrag};
#[cfg(test)]
mod tests;

use crate::app_state::AppState;
pub(crate) use editor::Editor;
pub(crate) use paint::{paint, paint_menu};
use pg_model::{
    AttrValue, AttributeTarget, BlockId, BlockKind, Document, KindId, Node, NodeFlags, NodeId,
    Point2D, Rect, ResolvedCommand as Cmd, Size2D,
};

#[derive(Clone, Copy)]
pub(crate) enum Row {
    /// A horizontal group of rows. Children share one vertical band and are
    /// laid out left to right; the group itself can be nested in another group.
    Group {
        children: &'static [Row],
        gap: f64,
    },
    Column {
        children: &'static [Row],
        gap: f64,
    },
    Grid {
        children: &'static [Row],
        columns: usize,
        gap: f64,
    },
    Stack(&'static [Row]),
    Container {
        child: &'static Row,
        padding: f64,
        width: Length,
    },
    Section {
        key: &'static str,
        label: &'static str,
        children: &'static [Row],
    },
    Tabs {
        key: &'static str,
        pages: &'static [(&'static str, &'static [Row])],
    },
    ScrollArea {
        key: &'static str,
        height: f64,
        children: &'static [Row],
    },
    Divider,
    Spacer(f64),
    Preview {
        inputs: &'static [&'static str],
        height: f64,
        framing: fn(&Node) -> f64,
    },
    Text {
        key: &'static str,
        placeholder: &'static str,
        lines: usize,
    },
    /// One tile per image / video / audio block of a composite node. The
    /// row itself is flexible; `size_for` adds the media height so the
    /// layout gives the strip exactly the tiles' worth of room.
    MediaStrip,
    Number(Number),
    Choice {
        key: &'static str,
        label: &'static str,
        items: &'static [&'static str],
    },
    Toggle {
        key: &'static str,
        label: &'static str,
    },
    Button {
        label: &'static str,
        action: fn(NodeId, &Node) -> Vec<Cmd>,
    },
}
impl Row {
    /// Validate bounds at compile time for static panel definitions.
    const fn number(n: Number) -> Self {
        assert!(n.min < n.max && n.step > 0);
        assert!(n.min <= n.default && n.default <= n.max);
        assert!((n.max as i64 - n.min as i64) % n.step as i64 == 0);
        assert!((n.default as i64 - n.min as i64) % n.step as i64 == 0);
        Self::Number(n)
    }
    fn key(self) -> Option<&'static str> {
        match self {
            Self::Text { key, .. } | Self::Choice { key, .. } | Self::Toggle { key, .. } => {
                Some(key)
            }
            Self::Number(n) => Some(n.key),
            _ => None,
        }
    }
}

pub(crate) struct Panel {
    title: &'static str,
    width: f64,
    rows: &'static [Row],
}

pub(crate) fn panel(kind: KindId) -> Option<&'static Panel> {
    crate::node_registry::NodeKindRegistry::entry(kind)?.panel()
}
const HEADER: f64 = 40.;
const GAP: f64 = 8.;
const PAD: f64 = 16.;
const OPTION: f64 = 28.;
const MIN_SCALE: f64 = 0.42;
type Menu = Option<(NodeId, &'static str)>;

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect::new(Point2D::from_f64(x, y), Size2D::from_f64(w, h))
}
pub(crate) fn minimum(node: &Node) -> Size2D {
    let size = panel(node.kind).map_or_else(|| Size2D::from_f64(32., 32.), Panel::minimum);
    let mut size = node.port_layout_size(size);
    if node.kind == pg_model::COMPOSITE_KIND {
        size.height = size.height + pg_model::Fixed::from_f64(media_height(node));
    }
    size
}

pub(crate) fn manual_size(node: &Node, requested: Size2D) -> Size2D {
    let min = minimum(node);
    Size2D::new(
        requested.width.max(min.width),
        requested.height.max(min.height),
    )
}

pub(crate) fn size_for(node: &Node) -> Option<Size2D> {
    let spec = panel(node.kind)?;
    let folded = node.flags.contains(NodeFlags::COLLAPSED);
    let mut size = if node.size_adjust == pg_model::SizeAdjust::Manual {
        manual_size(node, node.transform.size)
    } else {
        spec.size(false)
    };
    if folded {
        size.height = pg_model::Fixed::from_f64(HEADER);
    } else if node.kind == pg_model::COMPOSITE_KIND {
        size.height = size.height + pg_model::Fixed::from_f64(media_height(node));
    }
    Some(node.port_layout_size(size))
}

fn property(id: NodeId, key: &str, value: AttrValue) -> Cmd {
    Cmd::SetAttribute {
        target: AttributeTarget::Node(id),
        key: key.into(),
        value,
    }
}

/// Height of one media tile in the composite media strip, in world units.
pub(super) const MEDIA_TILE: f64 = 72.;

fn media_stride() -> f64 {
    MEDIA_TILE + GAP
}

/// Extra height a composite node needs for its media strip.
pub(crate) fn media_height(node: &Node) -> f64 {
    let count = pg_model::blocks_of(node)
        .map(|blocks| blocks.media().count())
        .unwrap_or(0);
    if count == 0 {
        0.
    } else {
        count as f64 * MEDIA_TILE + (count - 1) as f64 * GAP
    }
}

/// The `index`-th media tile inside a strip cell.
pub(super) fn media_tile(strip: Rect, index: usize) -> Rect {
    rect(
        strip.origin.x.to_f64(),
        strip.origin.y.to_f64() + index as f64 * media_stride(),
        strip.size.width.to_f64(),
        MEDIA_TILE,
    )
}

/// The remove button of the `index`-th media tile.
pub(super) fn media_remove(strip: Rect, index: usize) -> Rect {
    let tile = media_tile(strip, index);
    rect(
        tile.max().x.to_f64() - 26.,
        tile.min().y.to_f64() + 6.,
        20.,
        20.,
    )
}

fn media_tile_at(strip: Rect, at: Point2D) -> Option<usize> {
    let first = media_tile(strip, 0);
    if at.x < first.min().x || at.x > first.max().x {
        return None;
    }
    let offset = (at.y - strip.origin.y).to_f64();
    if offset < 0. {
        return None;
    }
    let index = (offset / media_stride()) as usize;
    media_tile(strip, index).contains(at).then_some(index)
}

fn string<'a>(node: &'a Node, key: &str) -> Option<&'a str> {
    node.attributes.get(key).and_then(AttrValue::as_str)
}

/// Text shown in a composite node cell. Composite blocks are stored as one
/// versioned attribute, so the fixed cells are projections of that list.
pub(crate) fn cell_text(node: &Node, key: &str) -> String {
    if node.kind != pg_model::COMPOSITE_KIND {
        return string(node, key).unwrap_or_default().to_owned();
    }
    let block_kind = composite_block_kind(key);
    pg_model::CompositeBlocks::from_attributes(&node.attributes)
        .and_then(|blocks| {
            blocks
                .blocks
                .iter()
                .find(|block| block.kind == block_kind)
                .map(|block| block.text.clone())
        })
        .unwrap_or_default()
}

fn composite_block_kind(key: &str) -> BlockKind {
    match key {
        composite::FORMULA_KEY => BlockKind::Formula,
        composite::CODE_KEY => BlockKind::Code,
        _ => BlockKind::Paragraph,
    }
}

/// Write one composite cell back into the block attribute in a single command.
pub(crate) fn set_cell_text(
    state: &mut AppState,
    id: NodeId,
    key: &str,
    value: String,
) -> Result<(), String> {
    let Some(node) = state.document.nodes().get(id) else {
        return Ok(());
    };
    if node.flags.contains(NodeFlags::LOCKED) || node.kind != pg_model::COMPOSITE_KIND {
        return editor::commit_value(state, id, key, value);
    }
    if !matches!(
        key,
        composite::PARAGRAPH_KEY | composite::FORMULA_KEY | composite::CODE_KEY
    ) {
        return Ok(());
    }
    if key == composite::CODE_KEY {
        return set_code_text(state, id, value);
    }
    let mut blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes)
        .unwrap_or_else(pg_model::CompositeBlocks::with_defaults);
    let block_kind = composite_block_kind(key);
    let Some(block) = blocks
        .blocks
        .iter_mut()
        .find(|block| block.kind == block_kind)
    else {
        return Ok(());
    };
    if block.text == value {
        return Ok(());
    }
    block.text = value;
    state.submit_payload(blocks.command(id));
    Ok(())
}

/// The code cell creates its block lazily so fresh topics stay compact.
fn set_code_text(state: &mut AppState, id: NodeId, value: String) -> Result<(), String> {
    let Some(node) = state.document.nodes().get(id) else {
        return Ok(());
    };
    let mut blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes)
        .unwrap_or_else(pg_model::CompositeBlocks::with_defaults);
    let existing = blocks
        .blocks
        .iter_mut()
        .find(|block| block.kind == BlockKind::Code);
    match existing {
        Some(block) => {
            if block.text == value {
                return Ok(());
            }
            block.text = value;
        }
        None if value.is_empty() => return Ok(()),
        None => {
            blocks.append_code(value);
        }
    }
    state.submit_payload(blocks.command(id));
    Ok(())
}

/// How a picked media file lands in a composite note.
#[derive(Clone, Copy)]
pub(crate) enum MediaTarget {
    /// Append a new media block.
    Append,
    /// Replace the bytes of an existing block.
    Replace(BlockId),
}

/// Store `asset` in a composite note, appending a media block or replacing
/// an existing one. One command, one undo unit.
pub(crate) fn apply_media_asset(
    state: &mut AppState,
    id: NodeId,
    kind: BlockKind,
    asset: pg_model::AssetRef,
    target: MediaTarget,
) {
    let Some(node) = state.document.nodes().get(id) else {
        return;
    };
    if node.flags.contains(NodeFlags::LOCKED) || node.kind != pg_model::COMPOSITE_KIND {
        return;
    }
    let mut blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes)
        .unwrap_or_else(pg_model::CompositeBlocks::with_defaults);
    match target {
        MediaTarget::Append => match kind {
            BlockKind::Image => {
                blocks.append_image(asset);
            }
            BlockKind::Video => {
                blocks.append_video(asset);
            }
            BlockKind::Audio => {
                blocks.append_audio(asset);
            }
            _ => return,
        },
        MediaTarget::Replace(block) => {
            if blocks.set_block_asset(block, asset).is_err() {
                return;
            }
        }
    }
    state.submit_payload(blocks.command(id));
}

/// Paste a clipboard image into the selected composite note.
pub(crate) fn paste_image_block(state: &mut AppState, id: NodeId, image: &gpui_kit::Image) {
    if image.bytes().is_empty() {
        return;
    }
    let asset = state
        .document
        .assets_mut()
        .put(image.format().mime_type(), image.bytes());
    apply_media_asset(state, id, BlockKind::Image, asset, MediaTarget::Append);
}

fn paste_button(r: Rect) -> Rect {
    rect(r.max().x.to_f64() - 83., r.min().y.to_f64() + 7., 76., 24.)
}

enum Hit {
    Paste(NodeId),
    Slide(SliderDrag),
    Edit(NodeId, &'static str),
    Choose(NodeId, &'static str),
    /// A media tile of a composite note (double-click replaces its bytes).
    Media(NodeId, BlockId),
    /// The remove button on a media tile.
    RemoveMedia(NodeId, BlockId),
    Submit(NodeId, Vec<Cmd>),
    View(NodeId, &'static str, usize),
    Dismiss,
}

#[cfg(test)]
fn hit(doc: &Document, at: Point2D, menu: Menu) -> Option<Hit> {
    hit_in(doc, at, menu, &View::default(), None)
}

fn hit_in(
    doc: &Document,
    at: Point2D,
    menu: Menu,
    view: &View,
    viewport: Option<Rect>,
) -> Option<Hit> {
    if let Some((owner, key)) = menu {
        let node = doc.nodes().get(owner)?;
        let origin = doc.spatial().bounds_of(owner)?.rect.origin;
        let local = Point2D::ORIGIN + origin.vector_to(at);
        if !node.flags.contains(NodeFlags::LOCKED)
            && doc.is_node_visible(owner)
            && let Some((text, _)) = panel(node.kind)?
                .menu(
                    owner,
                    key,
                    node.transform.size,
                    view,
                    viewport.map(|v| v.translate(origin.vector_to(Point2D::ORIGIN))),
                )
                .find(|(_, r)| r.contains(local))
        {
            let cmds = (string(node, key) != Some(text))
                .then(|| property(owner, key, AttrValue::Str(text.into())))
                .into_iter()
                .collect();
            return Some(Hit::Submit(owner, cmds));
        }
        return Some(Hit::Dismiss);
    }
    let id = pg_interaction::tool::hit_test(doc, at)?;
    let node = doc.nodes().get(id)?;
    let spec = panel(node.kind)?;
    if node.flags.contains(NodeFlags::LOCKED) {
        return Some(Hit::Submit(id, vec![]));
    }
    let local = Point2D::ORIGIN + doc.spatial().bounds_of(id)?.rect.origin.vector_to(at);
    let folded = node.flags.contains(NodeFlags::COLLAPSED);
    if spec
        .fold(node.transform.size.width.to_f64())
        .contains(local)
    {
        if node.size_adjust == pg_model::SizeAdjust::Manual {
            return Some(Hit::Submit(
                id,
                vec![Cmd::SetNodeFlag {
                    id,
                    flag: NodeFlags::COLLAPSED.bits(),
                    enabled: !folded,
                }],
            ));
        }
        return Some(Hit::Submit(
            id,
            vec![
                Cmd::SetNodeFlag {
                    id,
                    flag: NodeFlags::COLLAPSED.bits(),
                    enabled: !folded,
                },
                Cmd::SetTransform {
                    id,
                    transform: pg_model::Transform2D {
                        size: node.port_layout_size(spec.size(!folded)),
                        ..node.transform
                    },
                },
            ],
        ));
    }
    if folded {
        return None;
    }
    spec.cells(id, node.transform.size, view)
        .into_iter()
        .rev()
        .filter(|c| c.clip.contains(local) && c.bounds.contains(local))
        .find_map(|cell| hit_cell(doc, id, node, local, cell, view))
}

fn hit_cell(
    doc: &Document,
    id: NodeId,
    node: &Node,
    local: Point2D,
    cell: Cell,
    view: &View,
) -> Option<Hit> {
    let bounds = cell.bounds;
    match cell.row {
        Row::Section { key, .. } => Some(Hit::View(id, key, usize::from(view.get(id, key) == 0))),
        Row::Tabs { key, pages } => {
            let index = cell.tab_at(local, pages.len())?;
            Some(Hit::View(id, key, index))
        }
        Row::Group { .. }
        | Row::Column { .. }
        | Row::Container { .. }
        | Row::Grid { .. }
        | Row::Stack(_)
        | Row::ScrollArea { .. }
        | Row::Divider
        | Row::Spacer(_) => None,
        Row::Preview { .. } => paste_button(bounds)
            .contains(local)
            .then_some(Hit::Paste(id)),
        Row::MediaStrip => {
            let index = media_tile_at(bounds, local)?;
            let blocks = pg_model::blocks_of(node)?;
            let block = blocks.media().nth(index)?;
            if media_remove(bounds, index).contains(local) {
                Some(Hit::RemoveMedia(id, block.id))
            } else {
                Some(Hit::Media(id, block.id))
            }
        }
        Row::Text { key, .. } => Some(Hit::Edit(id, key)),
        Row::Number(n) => n.hit(doc.id, id, node, bounds, local),
        Row::Choice { key, .. } => Some(Hit::Choose(id, key)),
        Row::Toggle { key, .. } => {
            let value = node
                .attributes
                .get(key)
                .and_then(AttrValue::as_bool)
                .unwrap_or(false);
            Some(Hit::Submit(
                id,
                vec![property(id, key, AttrValue::Bool(!value))],
            ))
        }
        Row::Button { action, .. } => Some(Hit::Submit(id, action(id, node))),
    }
}

fn apply(state: &mut AppState, id: NodeId, commands: Vec<Cmd>) {
    state.cancel_drag();
    state.wiring.selected = None;
    state.selection.select(id);
    if !commands.is_empty() {
        state.submit_payloads(commands);
    }
}

/// The composite media tile under a canvas point, for double-click file
/// replacement.
pub(crate) fn media_at(
    doc: &Document,
    at: Point2D,
    view: &View,
) -> Option<(NodeId, BlockId, BlockKind)> {
    let id = pg_interaction::tool::hit_test(doc, at)?;
    let node = doc.nodes().get(id)?;
    if node.kind != pg_model::COMPOSITE_KIND
        || node.flags.contains(NodeFlags::LOCKED)
        || node.flags.contains(NodeFlags::COLLAPSED)
    {
        return None;
    }
    let spec = panel(node.kind)?;
    let origin = doc.spatial().bounds_of(id)?.rect.origin;
    let local = Point2D::ORIGIN + origin.vector_to(at);
    let Some(blocks) = pg_model::blocks_of(node) else {
        return None;
    };
    for cell in spec.cells(id, node.transform.size, view) {
        if let Row::MediaStrip = cell.row
            && cell.clip.contains(local)
            && let Some(index) = media_tile_at(cell.bounds, local)
            && let Some(block) = blocks.media().nth(index)
        {
            return Some((id, block.id, block.kind));
        }
    }
    None
}
