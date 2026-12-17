//! Geometry shared by the creation preview and the committed shape.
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

fn default_transform(kind: KindId, center: Point2D) -> Transform2D {
    let size = crate::node_registry::NodeKindRegistry::default_size(kind);
    Transform2D {
        position: center - Vector2D::from_f64(size.width.to_f64() / 2., size.height.to_f64() / 2.),
        size,
        ..Transform2D::identity()
    }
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

    pub fn create_kind_at_window(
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

    fn create_measured(
        &mut self,
        kind: KindId,
        center: Point2D,
        measure: impl FnOnce(&str) -> (f64, f64),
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

    fn add_node<'a>(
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
        let id = self.add_node(kind, t, SizeAdjust::Manual, []);
        if self.document.nodes().contains(id) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app_state::tests::test_state, canvas_view::canvas_layout};

    #[test]
    fn media_placement_preserves_ports_and_undoes_the_whole_node() {
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::MEDIA_VIDEO);
        let center = Point2D::from_f64(100., 50.);
        let id = state.create_media_node(kind, "clip", "video/mp4", center, Some("cover"));
        let tree = pg_model::build_render_tree(&state.document, &state.plugins);
        assert!(matches!(&tree.get(id).unwrap().descriptor,
            pg_model::RenderDescriptor::Video { asset_hash, mime, poster_hash }
            if asset_hash == "clip" && mime == "video/mp4" && poster_hash == "cover"
        ));
        assert_eq!(tree.get(id).unwrap().world_bounds.center(), center);
        assert_eq!(
            state.document.nodes().get(id).unwrap().ports(),
            crate::seed::ports_for_kind(kind).unwrap()
        );
        assert!(state.undo());
        assert!(!state.document.nodes().contains(id));
        assert!(state.redo());
        assert_eq!(state.document.nodes().get(id).unwrap().kind, kind);
    }

    #[test]
    fn reverse_drag_matches_preview_and_undo_removes_whole_creation() {
        let mut s = test_state();
        s.set_create_kind(CreateKind::Rect);
        let start = Point2D::from_f64(300., 250.);
        let end = Point2D::from_f64(105., 140.);
        s.begin_create(start, 1);
        s.cursor_world = (105., 140.);
        let expected = preview(&s).unwrap().0;
        assert_eq!(expected, Rect::new(end, Size2D::from_f64(195., 110.)));
        s.finish_create_drag(end);
        let id = s.selection.anchor().unwrap();
        let layout = canvas_layout(&s, |_, _| (0., 18.));
        assert_eq!(layout.spatial().bounds_of(id).unwrap().rect, expected);
        assert!(s.undo());
        assert!(s.document.nodes().is_empty());
        assert!(s.redo());
        assert_eq!(s.document.spatial().bounds_of(id).unwrap().rect, expected);
    }

    #[test]
    fn empty_double_click_tolerates_jitter_but_not_drags_or_tab_changes() {
        let mut clicks = EmptyClick::default();
        let doc = pg_model::DocumentId::new();
        let p = Point2D::from_f64(200., 120.);
        let q = Point2D::from_f64(206., 124.);
        let now = Instant::now();
        let later = now + Duration::from_millis(300);
        assert!(!clicks.press(doc, p, 1, now));
        clicks.moved(q);
        assert!(clicks.press(doc, q, 1, later));
        assert!(!clicks.press(doc, p, 1, later));
        clicks.moved(Point2D::ORIGIN);
        assert!(!clicks.press(doc, p, 2, later));
        assert!(!clicks.press(pg_model::DocumentId::new(), q, 2, later));
        clicks.clear();
        assert!(!clicks.press(doc, p, 1, now));
        assert!(!clicks.press(doc, p, 1, now + Duration::from_secs(1)));
    }

    #[test]
    fn keyboard_card_uses_live_pointer_after_pan_zoom_and_docking() {
        let mut s = test_state();
        s.set_canvas_origin(210., 70.);
        s.set_viewport(800., 600.);
        s.camera.center = Point2D::from_f64(-150., -90.);
        s.camera.set_scale(Fixed::from_f64(1.25));
        let expected = s.screen_to_world(550., 285.);
        let camera = s.camera.clone();
        s.cursor_world = (999., -333.);
        for _ in 0..2 {
            let center = s.screen_to_world(550., 285.);
            let id = s.create_kind_at(KindId::from_u128(crate::node_registry::NOTE), center);
            let layout = canvas_layout(&s, |_, _| (0., 18.));
            assert_eq!(
                layout.spatial().bounds_of(id).unwrap().rect.center(),
                expected
            );
            assert_eq!(s.camera, camera);
        }
    }

    #[test]
    fn every_quick_create_item_is_visible_and_pickable_at_the_click() {
        let mut state = test_state();
        let center = Point2D::from_f64(-22., -55.);
        for entry in crate::node_registry::NodeKindRegistry::creatable() {
            let id = state.create_measured(entry.kind(), center, |_| (36., 18.));
            let layout = canvas_layout(&state, |_, _| (36., 18.));
            let tree = pg_model::build_render_tree_for_camera(
                &layout,
                &state.plugins,
                &state.camera,
                Size2D::from_f64(800., 600.),
            );
            assert!(
                tree.visible().any(|n| n.id == id),
                "missing kind {}",
                entry.id
            );
            assert_eq!(tree.get(id).unwrap().world_bounds.center(), center);
            assert_eq!(pg_interaction::tool::hit_test(&layout, center), Some(id));
            assert!(state.undo());
        }
    }

    #[test]
    fn mindmap_branch_survives_history_and_reload() {
        use pg_model::mindmap::{Direction, navigate, parent};
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::RECT);
        let root = state.create_kind_at(kind, Point2D::ORIGIN);
        assert_eq!(state.create_sibling_node(root, kind), None);
        let first = state.create_child_node(root, kind).unwrap();
        let leaf = state.create_child_node(first, kind).unwrap();
        let second = state.create_sibling_node(first, kind).unwrap();
        let bounds = |id| state.document.spatial().bounds_of(id).unwrap().rect;
        assert!(bounds(first).max().y < bounds(second).min().y);
        assert_eq!(parent(&state.document, second), Some(root));
        assert!(state.undo());
        assert!(!state.document.nodes().contains(second));
        assert!(state.document.nodes().contains(leaf));
        assert!(state.redo());
        let doc = pg_model::Document::from_bytes(&state.document.to_bytes().unwrap()).unwrap();
        assert_eq!(navigate(&doc, first, Direction::Down), Some(second));
        assert_eq!(navigate(&doc, second, Direction::Up), Some(first));
        assert_eq!(navigate(&doc, first, Direction::Right), Some(leaf));
        assert_eq!(parent(&doc, leaf), Some(first));
        assert_eq!(parent(&doc, second), Some(root));
    }

    #[test]
    fn ordinary_wires_are_not_mindmap_branches() {
        let mut state = test_state();
        let kind = KindId::from_u128(crate::node_registry::RECT);
        let root = state.create_kind_at(kind, Point2D::ORIGIN);
        let target = state.create_kind_at(kind, Point2D::from_f64(500., 0.));
        state.submit_payload(Cmd::AddEdge {
            id: EdgeId::new(),
            kind,
            source: root,
            target,
        });
        assert_eq!(state.create_sibling_node(target, kind), None);
        assert_eq!(state.create_child_node(NodeId::new(), kind), None);
    }

    #[test]
    fn project_reopens_with_fold_and_child_creation_expands_in_one_edit() {
        use pg_model::NodeFlags;

        let mut state = test_state();
        state.create_project("Folded mind map").unwrap();
        let project = state.project_id.unwrap();
        let kind = KindId::from_u128(crate::node_registry::RECT);
        let root = state.create_kind_at(kind, Point2D::from_f64(4000., 100.));
        let child = state.create_child_node(root, kind).unwrap();
        state.submit_payload(Cmd::SetNodeFlag {
            id: root,
            flag: NodeFlags::BRANCH_COLLAPSED.bits(),
            enabled: true,
        });
        state.try_save_tab(state.active_tab_index()).unwrap();
        state.open_project(project).unwrap();
        assert!(state.document.is_branch_collapsed(root));
        assert!(state.document.is_branch_hidden(child));
        let new_child = state.create_child_node(root, kind).unwrap();
        assert!(state.document.is_node_visible(child));
        assert!(state.document.is_node_visible(new_child));
        assert!(state.undo());
        assert!(state.document.is_branch_collapsed(root));
        assert!(state.document.is_branch_hidden(child));
        assert!(!state.document.nodes().contains(new_child));
        assert!(state.redo());
        assert!(state.document.is_node_visible(new_child));
    }
}
