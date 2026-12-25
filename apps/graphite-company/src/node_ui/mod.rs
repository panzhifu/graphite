//! Built-in node panels. Row coordinates are in local world units.
mod composite;
mod editor;
mod layout;
mod note;
pub(crate) use composite::{FORMULA_KEY, composite_panel};
pub(crate) use layout::View;
use layout::{Cell, Length};
mod number;
mod paint;
pub(crate) use number::{Number, SliderDrag};
mod document;
mod employee;
mod task;
pub(crate) use document::document_panel;
pub(crate) use employee::employee_panel;
pub(crate) use task::task_panel;
mod simple_note;
#[cfg(all(test, feature = "agent"))]
pub(crate) use graphite_notes::NOTE_TITLE;
use graphite_notes::{BlockId, BlockKind};
pub(crate) use simple_note::simple_note_panel;
#[cfg(test)]
mod tests;

use crate::app_state::AppState;
pub(crate) use editor::Editor;
mod registry;
pub(crate) use paint::paint_menu;
use pg_model::{
    AttrValue, AttributeTarget, Document, Node, NodeFlags, NodeId, Point2D, Rect,
    ResolvedCommand as Cmd, Size2D,
};
pub(crate) use registry::{paint, read_only};

/// Panel layout DSL. Production composite panels currently build only
/// `Text` / `Choice` / `BlockStrip`; `Group`, `Number`, `Preview`, `Toggle`
/// and the structural variants are still exercised by layout unit tests that
/// construct local `Panel` fixtures. Drop a variant together with its
/// layout / paint / hit-test arms when no test or panel needs it.
#[allow(
    dead_code,
    reason = "layout DSL superset covered by node_ui unit tests"
)]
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
    /// One tile per code / image / video / audio block of a composite node.
    /// The row itself is flexible; `size_for` adds the tile height so the
    /// layout gives the strip exactly the blocks' worth of room.
    BlockStrip,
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

pub(crate) fn is_composite(node: &Node) -> bool {
    node.kind == graphite_notes::COMPOSITE_KIND && graphite_notes::editable(node)
}

pub(crate) fn panel(node: &Node) -> Option<&'static Panel> {
    use graphite_company_model::{CompanyContent, DISPLAY_CARD, TEXT_CARD};
    match node.kind {
        DISPLAY_CARD | TEXT_CARD => match CompanyContent::read(node).ok()? {
            CompanyContent::Task(_) => Some(task_panel()),
            CompanyContent::Document(_) => Some(document_panel()),
            _ => Some(employee_panel()),
        },
        kind if graphite_notes::is_note(kind) && !graphite_notes::editable(node) => None,
        kind => crate::node_registry::NodeKindRegistry::entry(kind)
            .filter(|e| !e.is_template())?
            .panel(),
    }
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
    let size = panel(node).map_or_else(|| Size2D::from_f64(32., 32.), Panel::minimum);
    let mut size = node.port_layout_size(size);
    if node.kind == graphite_notes::COMPOSITE_KIND {
        size.height = size.height + pg_model::Fixed::from_f64(block_strip_height(node));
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
    let spec = panel(node)?;
    let folded = node.flags.contains(NodeFlags::COLLAPSED);
    let size = if folded {
        Size2D::from_f64(node.transform.size.width.to_f64(), HEADER)
    } else if node.size_adjust == pg_model::SizeAdjust::Manual {
        manual_size(node, node.transform.size)
    } else {
        let mut size = spec.size(false);
        if node.kind == graphite_notes::COMPOSITE_KIND {
            size.height = size.height + pg_model::Fixed::from_f64(block_strip_height(node));
        }
        size
    };
    Some(node.port_layout_size(size))
}

fn property(id: NodeId, key: &str, value: AttrValue) -> Cmd {
    Cmd::SetAttribute {
        target: AttributeTarget::Node(id),
        key: key.into(),
        value,
    }
}

/// Height of one code / media tile in a composite block strip, in world units.
pub(super) const BLOCK_TILE: f64 = 72.;

fn tile_stride() -> f64 {
    BLOCK_TILE + GAP
}

/// Code and media blocks in list order; paragraph / formula use fixed cells.
fn block_tiles(node: &Node) -> Vec<graphite_notes::ContentBlock> {
    graphite_notes::blocks_of(node)
        .map(|blocks| {
            blocks
                .blocks
                .into_iter()
                .filter(|block| block.kind == BlockKind::Code || block.kind.is_media())
                .collect()
        })
        .unwrap_or_default()
}

/// Extra height a composite node needs for its code / media tile strip.
pub(crate) fn block_strip_height(node: &Node) -> f64 {
    let count = block_tiles(node).len();
    if count == 0 {
        0.
    } else {
        count as f64 * BLOCK_TILE + (count - 1) as f64 * GAP
    }
}

/// The `index`-th tile inside a block strip cell.
pub(super) fn block_tile(strip: Rect, index: usize) -> Rect {
    rect(
        strip.origin.x.to_f64(),
        strip.origin.y.to_f64() + index as f64 * tile_stride(),
        strip.size.width.to_f64(),
        BLOCK_TILE,
    )
}

/// The remove button of the `index`-th tile.
pub(super) fn tile_remove(strip: Rect, index: usize) -> Rect {
    let tile = block_tile(strip, index);
    rect(
        tile.max().x.to_f64() - 26.,
        tile.min().y.to_f64() + 6.,
        20.,
        20.,
    )
}

fn tile_at(strip: Rect, at: Point2D) -> Option<usize> {
    let first = block_tile(strip, 0);
    if at.x < first.min().x || at.x > first.max().x {
        return None;
    }
    let offset = (at.y - strip.origin.y).to_f64();
    if offset < 0. {
        return None;
    }
    let index = (offset / tile_stride()) as usize;
    block_tile(strip, index).contains(at).then_some(index)
}

/// Screen-local rectangle of a code block's tile, for the text editor overlay.
pub(crate) fn block_tile_rect(
    doc: &Document,
    id: NodeId,
    block: BlockId,
    view: &View,
) -> Option<Rect> {
    let node = doc.nodes().get(id)?;
    let spec = panel(node)?;
    let strip = spec
        .cells(id, node.transform.size, view)
        .into_iter()
        .find(|cell| matches!(cell.row, Row::BlockStrip))?
        .bounds;
    let index = block_tiles(node).iter().position(|tile| tile.id == block)?;
    Some(block_tile(strip, index))
}

fn string<'a>(node: &'a Node, key: &str) -> Option<&'a str> {
    node.attributes.get(key).and_then(AttrValue::as_str)
}

#[cfg(test)]
pub(crate) const PARAGRAPH_KEY: &str = composite::PARAGRAPH_KEY;

pub(crate) fn cell_text(node: &Node, key: &str) -> String {
    if graphite_notes::is_note(node.kind) {
        return graphite_notes::field(node, key).unwrap_or_default();
    }
    if let Ok(value) = graphite_company_model::CompanyContent::read(node) {
        return value.field(key).unwrap_or_default().to_owned();
    }
    string(node, key).unwrap_or_default().to_owned()
}

pub(crate) fn company_title(doc: &Document, id: NodeId, text: &str) -> Option<Cmd> {
    use graphite_company_model::CompanyContent;
    let key = match CompanyContent::read(doc.nodes().get(id)?).ok()? {
        CompanyContent::Task(_) => "task.title",
        CompanyContent::Document(_) => "document.title",
        _ => return None,
    };
    CompanyContent::edit_field(doc, id, key, text.to_owned())
}

pub(crate) fn set_cell_text(
    state: &mut AppState,
    id: NodeId,
    key: &str,
    value: String,
) -> pg_error::AppResult<()> {
    if !state
        .engine
        .nodes()
        .get(id)
        .is_some_and(|n| graphite_notes::is_note(n.kind))
    {
        if state.engine.nodes().get(id).is_some_and(|node| {
            matches!(
                node.kind,
                graphite_company_model::DISPLAY_CARD | graphite_company_model::TEXT_CARD
            )
        }) {
            if let Some(cmd) =
                graphite_company_model::CompanyContent::edit_field(&state.engine, id, key, value)
            {
                state.submit_payload(cmd);
            }
            return Ok(());
        }
        return editor::commit_value(state, id, key, value);
    }
    if let Some(cmd) = graphite_notes::edit_field(&state.engine, id, key, &value) {
        state.submit_payload(cmd);
    }
    Ok(())
}

pub(crate) fn set_block_text(
    state: &mut AppState,
    id: NodeId,
    block: BlockId,
    value: String,
) -> pg_error::AppResult<()> {
    let Some(node) = state.engine.nodes().get(id) else {
        return Ok(());
    };
    if node.flags.contains(NodeFlags::LOCKED) || node.kind != graphite_notes::COMPOSITE_KIND {
        return Ok(());
    }
    let Some(mut blocks) = graphite_notes::blocks_of(node) else {
        return Ok(());
    };
    let target = match blocks.block(block) {
        Some(block) if block.kind == BlockKind::Code => block,
        _ => return Ok(()),
    };
    if target.text == value {
        return Ok(());
    }
    blocks.set_block_text(block, value)?;
    if let Some(cmd) = blocks.write_command(&state.engine, id) {
        state.submit_payload(cmd);
    }
    Ok(())
}

/// Append an empty code block to a composite note in one undoable command.
pub(crate) fn insert_code_block(state: &mut AppState, id: NodeId) -> Option<BlockId> {
    let node = state.engine.nodes().get(id)?;
    if node.flags.contains(NodeFlags::LOCKED) || node.kind != graphite_notes::COMPOSITE_KIND {
        return None;
    }
    let mut blocks = graphite_notes::blocks_of(node)?;
    let block = blocks.append_code("");
    state.submit_payload(blocks.write_command(&state.engine, id)?);
    graphite_notes::blocks_of(state.engine.nodes().get(id)?)?.block(block)?;
    Some(block)
}

/// How a picked media file lands in a composite note.
#[derive(Clone, Copy)]
pub(crate) enum MediaTarget {
    /// Append a new media block.
    Append,
    /// Replace the bytes of an existing block.
    Replace(BlockId),
}

impl MediaTarget {
    pub(super) fn accepts(self, node: &Node, kind: BlockKind) -> bool {
        kind.is_media()
            && graphite_notes::blocks_of(node).is_some_and(|blocks| match self {
                Self::Append => true,
                Self::Replace(id) => blocks.block(id).is_some_and(|b| b.kind == kind),
            })
    }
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
    let Some(node) = state.engine.nodes().get(id) else {
        return;
    };
    if node.flags.contains(NodeFlags::LOCKED) || node.kind != graphite_notes::COMPOSITE_KIND {
        return;
    }
    let Some(mut blocks) = graphite_notes::blocks_of(node) else {
        return;
    };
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
            if !blocks.block(block).is_some_and(|b| b.kind == kind)
                || blocks.set_block_asset(block, asset).is_err()
            {
                return;
            }
        }
    }
    if let Some(cmd) = blocks.write_command(&state.engine, id) {
        state.submit_payload(cmd);
    }
}

/// Paste a clipboard image into the selected composite note or image node.
pub(crate) fn paste_clipboard_image(
    state: &mut AppState,
    id: NodeId,
    image: &gpui_kit::Image,
) -> bool {
    let Some(node) = state.engine.nodes().get(id) else {
        return false;
    };
    if image.bytes().is_empty()
        || node.flags.contains(NodeFlags::LOCKED)
        || !state.engine.is_node_visible(id)
    {
        return false;
    }
    let composite = is_composite(node);
    if !composite && node.kind.get().as_u128() != crate::node_registry::IMAGE {
        return false;
    }
    let asset = state
        .engine
        .put_asset(image.format().mime_type(), image.bytes());
    if composite {
        apply_media_asset(state, id, BlockKind::Image, asset, MediaTarget::Append);
    } else {
        apply(
            state,
            id,
            vec![
                property(id, "asset_hash", AttrValue::Str(asset.hash)),
                property(id, "mime", AttrValue::Str(asset.mime)),
            ],
        );
    }
    true
}

fn paste_button(r: Rect) -> Rect {
    rect(r.max().x.to_f64() - 83., r.min().y.to_f64() + 7., 76., 24.)
}

enum Hit {
    Paste(NodeId),
    Slide(SliderDrag),
    Edit(NodeId, &'static str),
    Choose(NodeId, &'static str),
    /// A code tile of a composite note.
    EditBlock(NodeId, BlockId),
    /// A media tile (double-click replaces its bytes).
    Media(NodeId),
    /// The remove button on a code or media tile.
    RemoveBlock(NodeId, BlockId),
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
            && let Some((text, _)) = panel(node)?
                .menu(
                    owner,
                    key,
                    node.transform.size,
                    view,
                    viewport.map(|v| v.translate(origin.vector_to(Point2D::ORIGIN))),
                )
                .find(|(_, r)| r.contains(local))
        {
            if graphite_notes::is_note(node.kind) {
                let commands = graphite_notes::edit_field(doc, owner, key, text)
                    .into_iter()
                    .collect();
                return Some(Hit::Submit(owner, commands));
            }
            let cmds = (string(node, key) != Some(text))
                .then(|| property(owner, key, AttrValue::Str(text.into())))
                .into_iter()
                .collect();
            return Some(Hit::Submit(owner, cmds));
        }
        return Some(Hit::Dismiss);
    }
    registry::press(doc, at, view)
}
fn press_panel(doc: &Document, id: NodeId, local: Point2D, view: &View) -> Option<Hit> {
    let node = doc.nodes().get(id)?;
    let spec = panel(node)?;
    if node.flags.contains(NodeFlags::LOCKED) {
        return Some(Hit::Submit(id, vec![]));
    }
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
    if folded || node.kind == graphite_company_model::DISPLAY_CARD {
        return None;
    }
    spec.cells(id, node.transform.size, view)
        .into_iter()
        .rev()
        .filter(|c| c.clip.contains(local) && c.bounds.contains(local))
        .find_map(|cell| hit_cell(id, node, local, cell, view))
}

fn hit_cell(id: NodeId, node: &Node, local: Point2D, cell: Cell, view: &View) -> Option<Hit> {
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
        Row::BlockStrip => {
            let index = tile_at(bounds, local)?;
            let block = block_tiles(node).get(index)?.clone();
            if tile_remove(bounds, index).contains(local) {
                Some(Hit::RemoveBlock(id, block.id))
            } else if block.kind == BlockKind::Code {
                Some(Hit::EditBlock(id, block.id))
            } else {
                Some(Hit::Media(id))
            }
        }
        Row::Text { key, .. } => Some(Hit::Edit(id, key)),
        Row::Number(n) => n.hit(id, node, bounds, local),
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
    if node.kind != graphite_notes::COMPOSITE_KIND
        || node.flags.contains(NodeFlags::LOCKED)
        || node.flags.contains(NodeFlags::COLLAPSED)
    {
        return None;
    }
    let spec = panel(node)?;
    let origin = doc.spatial().bounds_of(id)?.rect.origin;
    let local = Point2D::ORIGIN + origin.vector_to(at);
    let tiles = block_tiles(node);
    for cell in spec.cells(id, node.transform.size, view) {
        if let Row::BlockStrip = cell.row
            && cell.clip.contains(local)
            && let Some(index) = tile_at(cell.bounds, local)
            && !tile_remove(cell.bounds, index).contains(local)
            && let Some(block) = tiles.get(index)
            && block.kind.is_media()
        {
            return Some((id, block.id, block.kind));
        }
    }
    None
}
