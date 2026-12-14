//! Built-in node panels. Row coordinates are in local world units.
mod editor;
mod number;
mod paint;
pub(crate) use number::{Number, SliderDrag};
mod storyboard;
#[cfg(test)]
mod tests;

use crate::app_state::AppState;
pub(crate) use editor::Editor;
pub(crate) use paint::paint;
use pg_model::{
    AttrValue, AttributeTarget, Document, KindId, Node, NodeFlags, NodeId, Point2D, Rect,
    ResolvedCommand as Cmd, Size2D,
};
pub(crate) use storyboard::{STORYBOARD, create_storyboard, storyboard_at_pointer};

#[derive(Clone, Copy)]
pub(crate) enum Row {
    /// A horizontal group of rows. Children share one vertical band and are
    /// laid out left to right; the group itself can be nested in another group.
    Group {
        children: &'static [Row],
        gap: f64,
    },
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
    fn height(self) -> f64 {
        match self {
            Self::Group { children, .. } => children
                .iter()
                .copied()
                .map(Self::height)
                .fold(0., f64::max),
            Self::Preview { height, .. } => height,
            Self::Text { lines, .. } if lines > 1 => lines as f64 * 20. + 18.,
            Self::Number(n) if n.slider => 58.,
            _ => 34.,
        }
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
    crate::node_registry::NodeKindRegistry::entry(kind).and_then(|entry| panel_for_id(entry.id))
}

/// Resolve a panel from a stable kind ID. This is the single dispatch point
/// for rich panels; the registry only stores the ID so `pg-app` keeps GPUI
/// panel definitions to itself.
fn panel_for_id(id: u128) -> Option<&'static Panel> {
    match id {
        STORYBOARD => Some(&storyboard::PANEL),
        _ => None,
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
impl Panel {
    fn rows(&self) -> impl Iterator<Item = (Row, Rect)> + '_ {
        self.fitted_rows(self.size(false))
    }
    fn fitted_rows(&self, size: Size2D) -> impl Iterator<Item = (Row, Rect)> + '_ {
        let extra = size.height.to_f64() - self.size(false).height.to_f64();
        let previews = self.preview_counts();
        let width = size.width.to_f64() - 2. * PAD;
        let mut pending = Vec::new();
        for (slot, row) in self.rows.iter().copied().enumerate() {
            let height = Self::row_height(row, width, extra, previews);
            let origin_y = HEADER
                + (0..slot)
                    .map(|i| Self::row_height(self.rows[i], width, extra, previews) + GAP)
                    .sum::<f64>();
            Self::flatten_row(row, rect(PAD, origin_y, width, height), &mut pending);
        }
        pending.into_iter()
    }
    /// Number of preview rows in the panel.
    fn preview_counts(&self) -> f64 {
        fn count(rows: &[Row]) -> f64 {
            rows.iter()
                .map(|row| match row {
                    Row::Preview { .. } => 1.,
                    Row::Group { children, .. } => count(children),
                    _ => 0.,
                })
                .sum()
        }
        count(self.rows)
    }
    fn row_height(row: Row, width: f64, extra: f64, previews: f64) -> f64 {
        match row {
            Row::Preview { height, .. } => height + extra / previews.max(1.),
            Row::Group { children, gap } => {
                let n = children.len() as f64;
                let child_width = ((width - gap * (n - 1.)) / n).max(0.);
                children
                    .iter()
                    .copied()
                    .map(|child| Self::row_height(child, child_width, extra, previews))
                    .fold(0., f64::max)
            }
            _ => row.height(),
        }
    }
    fn flatten_row(row: Row, r: Rect, out: &mut Vec<(Row, Rect)>) {
        match row {
            Row::Group { children, gap } => {
                let width = r.size.width.to_f64();
                let height = r.size.height.to_f64();
                let n = children.len() as f64;
                let child_width = ((width - gap * (n - 1.)) / n).max(0.);
                let x0 = r.min().x.to_f64();
                let y0 = r.min().y.to_f64();
                for (i, child) in children.iter().copied().enumerate() {
                    let child_r =
                        rect(x0 + i as f64 * (child_width + gap), y0, child_width, height);
                    Self::flatten_row(child, child_r, out);
                }
            }
            other => out.push((other, r)),
        }
    }
    fn fold(&self, width: f64) -> Rect {
        rect(width - 44., 5., 28., 28.)
    }
    fn options(&self, key: &str, size: Size2D) -> std::vec::IntoIter<(&'static str, Rect)> {
        let mut choices = vec![];
        for (row, r) in self.fitted_rows(size) {
            if let Row::Choice { key: k, items, .. } = row
                && k == key
            {
                let top = (r.min().y.to_f64() - items.len() as f64 * OPTION - 3.).max(0.);
                for (i, &text) in items.iter().enumerate() {
                    choices.push((
                        text,
                        rect(
                            PAD,
                            top + i as f64 * OPTION,
                            size.width.to_f64() - 2. * PAD,
                            OPTION,
                        ),
                    ));
                }
            }
        }
        choices.into_iter()
    }
    pub(crate) fn size(&self, folded: bool) -> Size2D {
        let h = if folded {
            HEADER
        } else {
            HEADER + PAD - GAP + self.rows.iter().map(|row| row.height() + GAP).sum::<f64>()
        };
        Size2D::from_f64(self.width, h)
    }
    pub(crate) fn owns(&self, key: &str) -> bool {
        fn owns(rows: &[Row], key: &str) -> bool {
            rows.iter().any(|r| match r {
                Row::Group { children, .. } => owns(children, key),
                row => row.key() == Some(key),
            })
        }
        owns(self.rows, key) || matches!(key, "asset_hash" | "mime")
    }
}

pub(crate) fn minimum(node: &Node) -> Size2D {
    let size = if let Some(spec) = panel(node.kind) {
        let shrink = spec
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Preview { height, .. } => Some(*height - 72.),
                _ => None,
            })
            .fold(f64::INFINITY, f64::min);
        let count = spec
            .rows
            .iter()
            .filter(|row| matches!(row, Row::Preview { .. }))
            .count();
        let delta = if count == 0 {
            0.
        } else {
            shrink.max(0.) * count as f64
        };
        Size2D::from_f64(
            spec.width.min(264.),
            spec.size(false).height.to_f64() - delta,
        )
    } else {
        Size2D::from_f64(32., 32.)
    };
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

fn paste_button(r: Rect) -> Rect {
    rect(r.max().x.to_f64() - 83., r.min().y.to_f64() + 7., 76., 24.)
}

enum Hit {
    Paste(NodeId),
    Slide(SliderDrag),
    Edit(NodeId, &'static str),
    Choose(NodeId, &'static str),
    Submit(NodeId, Vec<Cmd>),
    Dismiss,
}

fn hit(doc: &Document, at: Point2D, menu: Menu) -> Option<Hit> {
    let id = pg_interaction::tool::hit_test(doc, at)?;
    let node = doc.nodes().get(id)?;
    let spec = panel(node.kind)?;
    if node.flags.contains(NodeFlags::LOCKED) {
        return Some(Hit::Submit(id, vec![]));
    }
    let local = Point2D::ORIGIN + doc.spatial().bounds_of(id)?.rect.origin.vector_to(at);
    if let Some((open, key)) = menu
        && open == id
    {
        if let Some((text, _)) = spec
            .options(key, node.transform.size)
            .find(|(_, r)| r.contains(local))
        {
            let changed = string(node, key) != Some(text);
            return Some(Hit::Submit(
                id,
                if changed {
                    vec![property(id, key, AttrValue::Str(text.into()))]
                } else {
                    vec![]
                },
            ));
        }
        return Some(Hit::Dismiss);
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
    if folded {
        return None;
    }
    let (row, bounds) = spec
        .fitted_rows(node.transform.size)
        .find(|(_, r)| r.contains(local))?;
    match row {
        Row::Group { .. } => unreachable!("groups are flattened by fitted_rows"),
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
