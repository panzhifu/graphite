//! Node creation paths and tools.
use super::group::{child_center, default_transform};
use crate::app_state::{AppState, CreateKind, MIN_CREATE_DRAG_PX};
use graphite_company_model::{CompanyContent, EmployeeId};
use graphite_company_model::{DocumentNode, TaskNode};
use pg_model::{
    AttrValue, AttributeTarget, EdgeId, Fixed, KindId, NodeId, Point2D, Rect,
    ResolvedCommand as Cmd, Size2D, SizeAdjust, Transform2D,
};
use std::time::{Duration, Instant};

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
    #[cfg(test)]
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
    pub(crate) fn create_measured_grouped(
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

    pub(crate) fn create_registered_kind(&mut self, kind: KindId, center: Point2D) -> NodeId {
        let transform = default_transform(kind, center, self.plugins());
        self.place_template(kind, transform, Self::click_mode(kind))
            .unwrap_or_else(NodeId::new)
    }

    pub(crate) fn create_employee_reference(
        &mut self,
        employee: EmployeeId,
        center: Point2D,
    ) -> Option<NodeId> {
        let seed = Seed::company(CompanyContent::Reference(employee))?;
        let transform = default_transform(seed.kind, center, self.plugins());
        self.place_seed(seed, transform, SizeAdjust::Manual)
    }

    fn place_template(
        &mut self,
        kind: KindId,
        transform: Transform2D,
        mode: SizeAdjust,
    ) -> Option<NodeId> {
        self.place_seed(Seed::from_kind(kind)?, transform, mode)
    }

    fn place_seed(
        &mut self,
        seed: Seed,
        transform: Transform2D,
        mode: SizeAdjust,
    ) -> Option<NodeId> {
        let group = self.group_at(child_center(transform));
        let id = self.insert_template(seed, transform, mode, group)?;
        self.wiring.selected = None;
        self.selection.select(id);
        Some(id)
    }

    fn insert_template(
        &mut self,
        seed: Seed,
        transform: Transform2D,
        mode: SizeAdjust,
        group: Option<NodeId>,
    ) -> Option<NodeId> {
        if let Some(group) = group {
            return self.add_node_in_group(group, transform, seed, mode);
        }
        let id = NodeId::new();
        self.submit_payloads(self.template_commands(id, seed, None, transform, mode));
        self.engine.nodes().contains(id).then_some(id)
    }

    #[cfg(test)]
    pub(crate) fn create_measured(
        &mut self,
        kind: KindId,
        center: Point2D,
        measure: impl FnOnce(&str) -> (f64, f64),
    ) -> NodeId {
        self.create_measured_in(kind, center, measure, None)
    }

    #[cfg(test)]
    fn create_measured_in(
        &mut self,
        kind: KindId,
        center: Point2D,
        _measure: impl FnOnce(&str) -> (f64, f64),
        group: Option<NodeId>,
    ) -> NodeId {
        let transform = default_transform(kind, center, self.plugins());
        Seed::from_kind(kind)
            .and_then(|seed| self.insert_template(seed, transform, Self::click_mode(kind), group))
            .unwrap_or_else(NodeId::new)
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
            default_transform(kind, center, self.plugins()),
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
        let Some(seed) = Seed::from_kind(kind) else {
            return id;
        };
        let mut commands = self.template_commands(id, seed, None, transform, mode);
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
        let parent = crate::mindmap::parent(&self.engine, selected)?;
        self.create_child_node(parent, kind)
    }

    pub(crate) fn create_child_node(&mut self, parent_id: NodeId, kind: KindId) -> Option<NodeId> {
        let parent = self.engine.nodes().get(parent_id)?;
        if parent.flags.contains(pg_model::NodeFlags::LOCKED)
            || !self.engine.is_node_visible(parent_id)
        {
            return None;
        }
        let size = crate::node_registry::NodeKindRegistry::default_size_with(kind, self.plugins());
        let position = crate::mindmap::child_position(&self.engine, parent_id, size)?;
        let transform = Transform2D {
            position,
            size,
            ..Transform2D::identity()
        };

        let id = NodeId::new();
        let mut commands = self.template_commands(
            id,
            Seed::from_kind(kind)?,
            None,
            transform,
            SizeAdjust::Auto,
        );
        commands.push(Cmd::AddEdge {
            id: EdgeId::new(),
            kind: crate::mindmap::BRANCH,
            source: parent_id,
            target: id,
        });
        if parent.flags.contains(crate::mindmap::BRANCH_COLLAPSED) {
            commands.push(Cmd::SetNodeFlag {
                id: parent_id,
                flag: crate::mindmap::BRANCH_COLLAPSED.bits(),
                enabled: false,
            });
        }
        self.submit_payloads(commands);
        self.engine.nodes().get(id)?;
        self.selection.select(id);
        Some(id)
    }

    fn place_shape(&mut self, kind: CreateKind, transform: Transform2D, mode: SizeAdjust) {
        let Some(registry_id) = kind.registry_id() else {
            return;
        };
        self.place_template(KindId::from_u128(registry_id), transform, mode);
    }

    pub(super) fn template_commands(
        &self,
        id: NodeId,
        seed: Seed,
        parent: Option<NodeId>,
        transform: Transform2D,
        mode: SizeAdjust,
    ) -> Vec<Cmd> {
        let position = parent
            .and_then(|group| self.engine.nodes().get(group))
            .map_or_else(|| self.engine.roots().len(), |group| group.children.len())
            as u8;
        let Seed { kind, content } = seed;
        let mut commands = vec![Cmd::AddNode {
            id,
            kind,
            parent,
            position,
            transform,
        }];
        if let Some(content) = content {
            commands.push(Cmd::SetNodeContent {
                id,
                content,
                expected_version: 0,
            });
        }
        if mode == SizeAdjust::Manual {
            commands.push(Cmd::ResizeNode {
                id,
                transform,
                mode,
            });
        }
        if let Some(ports) = crate::seed::ports_for_kind(kind, self.plugins()) {
            commands.push(Cmd::set_ports(id, ports));
        }
        commands
    }

    fn click_mode(kind: KindId) -> SizeAdjust {
        crate::node_registry::NodeKindRegistry::entry(kind).map_or(SizeAdjust::Manual, |e| e.mode)
    }

    pub(crate) fn create_default_shape_at(&mut self, center: Point2D) {
        let registry_id = KindId::from_u128(CreateKind::Note.registry_id().unwrap());
        self.place_shape(
            CreateKind::Note,
            default_transform(registry_id, center, self.plugins()),
            Self::click_mode(registry_id),
        );
    }
    pub(crate) fn create_shape_at(&mut self, center: Point2D) {
        let Some(registry_id) = self.create_kind.registry_id() else {
            return;
        };
        let kind = KindId::from_u128(registry_id);
        let mode = Self::click_mode(kind);
        self.place_shape(
            self.create_kind,
            default_transform(kind, center, self.plugins()),
            mode,
        );
    }
    pub(crate) fn begin_create(&mut self, at: Point2D, click_count: usize) {
        self.cancel_drag();
        // The first release already created the shape. Suppress the second
        // press only if it actually landed back on that shape.
        if click_count > 1
            && self.selection.anchor().is_some_and(|id| {
                self.engine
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
            let transform = Transform2D {
                position: r.origin,
                size: r.size,
                ..Transform2D::identity()
            };
            self.place_shape(self.create_kind, transform, SizeAdjust::Manual);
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
        CreateKind::Note => RenderDescriptor::Rect {
            corner_radius: 6,
            fill,
            stroke,
        },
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

pub(super) struct Seed {
    pub(super) kind: KindId,
    content: Option<pg_model::NodeContent>,
}

impl Seed {
    fn company(value: CompanyContent) -> Option<Self> {
        Some(Self {
            kind: value.kind(),
            content: Some(value.content().ok()?),
        })
    }

    fn from_kind(kind: KindId) -> Option<Self> {
        use crate::node_registry::{DISPLAY_CARD, DOCUMENT, EMPLOYEE, TASK, TEXT_CARD};
        match kind.get().as_u128() {
            TASK => Self::company(CompanyContent::Task(TaskNode::new("新任务"))),
            DOCUMENT => Self::company(CompanyContent::Document(DocumentNode::new("新文档"))),
            EMPLOYEE | DISPLAY_CARD | TEXT_CARD => None,
            _ if graphite_notes::is_note(kind) => Some(Self {
                kind,
                content: Some(graphite_notes::initial_content(kind, "")?),
            }),
            _ => Some(Self {
                kind,
                content: None,
            }),
        }
    }
}
