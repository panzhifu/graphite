//! Node creation paths and tools.
use super::group::{child_center, default_transform};
use crate::app_state::{AppState, CreateKind, DEFAULT_SHAPE_SIZE, MIN_CREATE_DRAG_PX};
use pg_model::{
    AttrValue, AttributeTarget, EdgeId, Fixed, KindId, NodeId, Point2D, Rect,
    ResolvedCommand as Cmd, Size2D, SizeAdjust, Transform2D, Vector2D,
};
use std::time::{Duration, Instant};

fn centered(center: Point2D) -> Rect {
    let (w, h) = DEFAULT_SHAPE_SIZE;
    Rect::new(
        center - Vector2D::from_f64(w / 2., h / 2.),
        Size2D::from_f64(w, h),
    )
}

fn drawn(start: Point2D, end: Point2D) -> Rect {
    let axis = |a: Fixed, b: Fixed| {
        let extent = (a - b).abs().max(Fixed::from_f64(32.));
        (if b < a { a - extent } else { a }, extent)
    };
    let (x, w) = axis(start.x, end.x);
    let (y, h) = axis(start.y, end.y);
    Rect::new(Point2D::new(x, y), Size2D::new(w, h))
}

impl AppState {
    pub fn create_node(
        &mut self,
        kind: KindId,
        transform: Transform2D,
        label: Option<&str>,
    ) -> NodeId {
        self.add_node(
            kind,
            transform,
            SizeAdjust::Auto,
            label.map(|text| ("label", text)),
        )
    }

    #[cfg(test)]
    pub fn create_kind_at(&mut self, kind: KindId, center: Point2D) -> NodeId {
        self.create_measured(kind, center, |text| (text.chars().count() as f64 * 9., 18.))
    }

    #[cfg(test)]
    pub(super) fn create_measured_grouped(
        &mut self,
        kind: KindId,
        center: Point2D,
        group: NodeId,
    ) -> NodeId {
        self.create_measured_in(
            kind,
            center,
            |text| (text.chars().count() as f64 * 9., 18.),
            Some(group),
        )
    }

    pub fn create_kind_at_window(
        &mut self,
        kind: KindId,
        center: Point2D,
        window: &gpui_kit::Window,
    ) -> NodeId {
        self.create_measured_in_window(kind, center, window)
    }

    pub(crate) fn create_measured_in_window(
        &mut self,
        kind: KindId,
        center: Point2D,
        window: &gpui_kit::Window,
    ) -> NodeId {
        let font_size = self.font.size();
        self.create_measured(kind, center, |text| {
            crate::canvas_view::measure_text(window, text, font_size)
        })
    }

    pub(crate) fn create_grouped_at_window(
        &mut self,
        kind: KindId,
        center: Point2D,
        window: &gpui_kit::Window,
        group: NodeId,
    ) -> NodeId {
        let font_size = self.font.size();
        self.create_measured_in(
            kind,
            center,
            |text| crate::canvas_view::measure_text(window, text, font_size),
            Some(group),
        )
    }

    pub(super) fn create_measured(
        &mut self,
        kind: KindId,
        center: Point2D,
        measure: impl FnOnce(&str) -> (f64, f64),
    ) -> NodeId {
        self.create_measured_in(kind, center, measure, None)
    }

    fn create_measured_in(
        &mut self,
        kind: KindId,
        center: Point2D,
        measure: impl FnOnce(&str) -> (f64, f64),
        group: Option<NodeId>,
    ) -> NodeId {
        use crate::node_registry::{Body, NodeKindRegistry};
        let entry = NodeKindRegistry::entry(kind);
        let mode = entry.map_or(SizeAdjust::Manual, |entry| entry.mode);
        let mut transform = default_transform(kind, center);
        if entry.is_some_and(|entry| entry.body == Body::Text) {
            let (w, h) = measure(crate::i18n::ui().text);
            let size = crate::canvas_view::text_box_size(w, h);
            transform.size = size;
            transform.position = center
                - Vector2D::new(
                    size.width / Fixed::from_f64(2.),
                    size.height / Fixed::from_f64(2.),
                );
        }
        if let Some(group) = group
            && let Some(id) = self.add_node_in_group(group, transform, kind, mode, [])
        {
            return id;
        }
        self.add_node(kind, transform, mode, [])
    }

    /// Store the asset reference in the same undo unit as the new node.
    pub fn create_media_node(
        &mut self,
        kind: KindId,
        hash: &str,
        mime: &str,
        center: Point2D,
        poster_hash: Option<&str>,
    ) -> NodeId {
        let attributes = [("asset_hash", hash), ("mime", mime)]
            .into_iter()
            .chain(poster_hash.map(|poster| ("poster_hash", poster)));
        self.add_node(
            kind,
            default_transform(kind, center),
            SizeAdjust::Manual,
            attributes,
        )
    }

    pub(super) fn add_node<'a>(
        &mut self,
        kind: KindId,
        transform: Transform2D,
        mode: SizeAdjust,
        attributes: impl IntoIterator<Item = (&'static str, &'a str)>,
    ) -> NodeId {
        let id = NodeId::new();
        let mut commands = vec![Cmd::AddNode {
            id,
            kind,
            parent: None,
            position: self.document.roots().len() as u8,
            transform,
        }];
        if mode == SizeAdjust::Manual {
            commands.push(Cmd::ResizeNode {
                id,
                transform,
                mode,
            });
        }
        if let Some(ports) = crate::seed::ports_for_kind(kind) {
            commands.push(Cmd::set_ports(id, ports));
        }
        commands.extend(
            attributes
                .into_iter()
                .map(|(key, value)| Cmd::SetAttribute {
                    target: AttributeTarget::Node(id),
                    key: key.into(),
                    value: AttrValue::Str(value.to_owned()),
                }),
        );
        self.submit_payloads(commands);
        id
    }

    pub(crate) fn create_sibling_node(&mut self, selected: NodeId, kind: KindId) -> Option<NodeId> {
        let parent = pg_model::mindmap::parent(&self.document, selected)?;
        self.create_child_node(parent, kind)
    }

    pub(crate) fn create_child_node(&mut self, parent_id: NodeId, kind: KindId) -> Option<NodeId> {
        let parent = self.document.nodes().get(parent_id)?;
        if parent.flags.contains(pg_model::NodeFlags::LOCKED)
            || !self.document.is_node_visible(parent_id)
        {
            return None;
        }
        let size = crate::node_registry::NodeKindRegistry::default_size(kind);
        let position = pg_model::mindmap::child_position(&self.document, parent_id, size)?;
        let transform = Transform2D {
            position,
            size,
            ..Transform2D::identity()
        };

        let id = NodeId::new();
        let mut commands = vec![
            Cmd::AddNode {
                id,
                kind,
                parent: None,
                position: self.document.roots().len() as u8,
                transform,
            },
            Cmd::AddEdge {
                id: EdgeId::new(),
                kind: pg_model::mindmap::BRANCH,
                source: parent_id,
                target: id,
            },
        ];
        if parent.flags.contains(pg_model::NodeFlags::BRANCH_COLLAPSED) {
            commands.push(Cmd::SetNodeFlag {
                id: parent_id,
                flag: pg_model::NodeFlags::BRANCH_COLLAPSED.bits(),
                enabled: false,
            });
        }
        if let Some(ports) = crate::seed::ports_for_kind(kind) {
            commands.push(Cmd::set_ports(id, ports));
        }
        if kind == pg_model::COMPOSITE_KIND {
            commands.push(pg_model::CompositeBlocks::with_defaults().command(id));
        }
        self.submit_payloads(commands);
        self.document.nodes().get(id)?;
        self.selection.select(id);
        Some(id)
    }

    fn place_shape(&mut self, kind: CreateKind, r: Rect) {
        let kind = match kind {
            CreateKind::None => return,
            CreateKind::Rect => KindId::from_u128(crate::node_registry::RECT),
            CreateKind::Ellipse => KindId::from_u128(crate::node_registry::ELLIPSE),
            CreateKind::Video => KindId::from_u128(crate::node_registry::MEDIA_VIDEO),
            CreateKind::Audio => KindId::from_u128(crate::node_registry::MEDIA_AUDIO),
        };
        let t = Transform2D {
            position: r.origin,
            size: r.size,
            ..Transform2D::identity()
        };
        let center = child_center(t);
        let group = self.group_at(center);
        let id = if let Some(group) = group {
            self.add_node_in_group(group, t, kind, SizeAdjust::Manual, [])
        } else {
            Some(self.add_node(kind, t, SizeAdjust::Manual, []))
        };
        if let Some(id) = id
            && self.document.nodes().contains(id)
        {
            self.wiring.selected = None;
            self.selection.select(id);
        }
    }
    pub(crate) fn create_default_shape_at(&mut self, center: Point2D) {
        self.place_shape(CreateKind::Rect, centered(center));
    }
    pub(crate) fn create_shape_at(&mut self, center: Point2D) {
        self.place_shape(self.create_kind, centered(center));
    }
    pub(crate) fn begin_create(&mut self, at: Point2D, click_count: usize) {
        self.cancel_drag();
        // The first release already created the shape. Suppress the second
        // press only if it actually landed back on that shape.
        if click_count > 1
            && self.selection.anchor().is_some_and(|id| {
                self.document
                    .spatial()
                    .bounds_of(id)
                    .is_some_and(|b| b.rect.contains(at))
            })
        {
            return;
        }
        self.create_start = Some(at);
        self.cursor_world = (at.x.to_f64(), at.y.to_f64());
    }
    pub(crate) fn creation_rect(&self, end: Point2D) -> Option<Rect> {
        let start = self.create_start?;
        let tolerance = Fixed::from_f64(MIN_CREATE_DRAG_PX) / self.camera.scale;
        (start.distance_squared_to(end) >= tolerance * tolerance).then(|| drawn(start, end))
    }
    pub(crate) fn finish_create_drag(&mut self, end: Point2D) {
        let bounds = self.creation_rect(end);
        let Some(start) = self.create_start.take() else {
            return;
        };
        if let Some(r) = bounds {
            self.place_shape(self.create_kind, r);
        } else {
            self.create_shape_at(start);
        }
    }
}

/// The OS uses physical pixels for double clicks. Allow a small amount of
/// pointer drift in logical pixels as well, only between empty-canvas clicks.
#[derive(Default)]
pub(crate) struct EmptyClick {
    last: Option<(pg_model::DocumentId, Point2D, Instant)>,
}

impl EmptyClick {
    pub fn clear(&mut self) {
        self.last = None;
    }
    pub fn press(
        &mut self,
        doc: pg_model::DocumentId,
        position: Point2D,
        count: usize,
        now: Instant,
    ) -> bool {
        if let Some((previous, at, time)) = self.last.take()
            && previous == doc
            && (count == 2
                || (now.duration_since(time) <= Duration::from_millis(450)
                    && position.distance_squared_to(at) <= Fixed::from_f64(64.)))
        {
            return true;
        }
        self.last = Some((doc, position, now));
        false
    }
    pub fn moved(&mut self, position: Point2D) {
        if self
            .last
            .is_some_and(|(_, at, _)| position.distance_squared_to(at) > Fixed::from_f64(64.))
        {
            self.clear();
        }
    }
}

pub(crate) fn preview(state: &AppState) -> Option<(Rect, pg_model::RenderDescriptor)> {
    use pg_model::{Color, RenderDescriptor, Stroke};
    let bounds = state.creation_rect(Point2D::from_f64(
        state.cursor_world.0,
        state.cursor_world.1,
    ))?;
    let fill = Some(Color::rgba(67, 132, 218, 56));
    let stroke = Some(Stroke {
        color: Color::rgba(67, 132, 218, 255),
        width: 1,
    });
    let shape = match state.create_kind {
        CreateKind::Rect => RenderDescriptor::Rect {
            corner_radius: 6,
            fill,
            stroke,
        },
        CreateKind::Ellipse => RenderDescriptor::Ellipse { fill, stroke },
        CreateKind::Video | CreateKind::Audio => {
            let placeholder = pg_model::Color::rgba(120, 120, 130, 255);
            RenderDescriptor::Rect {
                corner_radius: 6,
                fill: Some(placeholder),
                stroke,
            }
        }
        CreateKind::None => return None,
    };
    Some((bounds, shape))
}
