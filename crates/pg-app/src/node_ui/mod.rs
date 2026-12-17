//! Built-in node panels. Row coordinates are in local world units.
mod composite;
mod editor;
mod layout;
mod note;
pub(crate) use composite::{FORMULA_KEY, PARAGRAPH_KEY, composite_panel};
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
    AttrValue, AttributeTarget, Document, KindId, Node, NodeFlags, NodeId, Point2D, Rect,
    ResolvedCommand as Cmd, Size2D,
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
    node.port_layout_size(size)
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

fn string<'a>(node: &'a Node, key: &str) -> Option<&'a str> {
    node.attributes.get(key).and_then(AttrValue::as_str)
}

/// Text shown in a composite node cell. Composite blocks are stored as one
/// versioned attribute, so the two fixed cells are projections of that list.
pub(crate) fn cell_text(node: &Node, key: &str) -> String {
    if node.kind != pg_model::COMPOSITE_KIND {
        return string(node, key).unwrap_or_default().to_owned();
    }
    let block_kind = if key == composite::FORMULA_KEY {
        pg_model::BlockKind::Formula
    } else {
        pg_model::BlockKind::Paragraph
    };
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
    if !matches!(key, composite::PARAGRAPH_KEY | composite::FORMULA_KEY) {
        return Ok(());
    }
    let mut blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes)
        .unwrap_or_else(pg_model::CompositeBlocks::with_defaults);
    let block_kind = if key == composite::FORMULA_KEY {
        pg_model::BlockKind::Formula
    } else {
        pg_model::BlockKind::Paragraph
    };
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

fn paste_button(r: Rect) -> Rect {
    rect(r.max().x.to_f64() - 83., r.min().y.to_f64() + 7., 76., 24.)
}

enum Hit {
    Paste(NodeId),
    Slide(SliderDrag),
    Edit(NodeId, &'static str),
    Choose(NodeId, &'static str),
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
