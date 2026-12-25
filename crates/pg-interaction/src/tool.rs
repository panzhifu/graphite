//! Tool state machine: turns pointer input into selection changes and commands.

use pg_geometry::{Point2D, Rect, Size2D};
use pg_model::{
    Command, Document, EventId, MoveNodeOutcome, MoveNodeRequest, NodeId, OperationId, Revision,
    TransactionId, Transform2D,
};
use serde::{Deserialize, Serialize};

use crate::Selection;
use crate::snap::{self, SnapGuide, SnapSettings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ToolKind {
    #[default]
    Select,
    Hand,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolOutcome {
    None,
    SelectionChanged,
    Commands(Vec<Command>),
    /// Live node transforms during a drag. The host applies these as a visual
    /// preview without recording history; the final position is committed by
    /// a `Commands` outcome on pointer release.
    PreviewTransform(Vec<(NodeId, Transform2D)>),
    /// Like [`ToolOutcome::PreviewTransform`], but also carries the alignment
    /// guides that should be drawn while dragging.
    PreviewSnapped {
        transforms: Vec<(NodeId, Transform2D)>,
        guides: Vec<SnapGuide>,
    },
    /// Screen-space pan delta produced by the Hand tool; the host applies it
    /// to its camera.
    CameraPan(pg_geometry::Vector2D),
    /// The gesture could not produce a valid operation. The host should surface
    /// the stable error code without committing any partial commands.
    Rejected {
        code: pg_error::ErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone)]
enum Drag {
    Marquee {
        start: Point2D,
        additive: bool,
        index: Box<pg_model::SpatialIndex>,
    },
    MoveNodes {
        start: Point2D,
        origin: MoveOrigin,
        scene: Box<pg_model::collision::CollisionDrag>,
        /// World-space footprints of other nodes captured at drag start.
        candidates: Vec<pg_geometry::Rect>,
        /// Original visual rects of the moving nodes.
        moving: Vec<pg_geometry::Rect>,
    },
    Pan {
        start: Point2D,
        last: Point2D,
    },
}

#[derive(Debug, Clone)]
pub struct ToolState {
    tool: ToolKind,
    drag: Option<Drag>,
    collision: pg_model::collision::CollisionOptions,
    snap: SnapSettings,
    guides: Vec<SnapGuide>,
}

impl Default for ToolState {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolState {
    pub fn new() -> Self {
        Self::with_collision_options(pg_model::collision::CollisionOptions::default())
    }

    pub fn with_collision_options(collision: pg_model::collision::CollisionOptions) -> Self {
        Self {
            tool: ToolKind::Select,
            drag: None,
            collision,
            snap: SnapSettings::default(),
            guides: Vec::new(),
        }
    }

    /// Configure smart snapping. The threshold is in world units; use
    /// [`snap::threshold_world`] to convert from screen pixels.
    pub fn set_snap_settings(&mut self, snap: SnapSettings) {
        self.snap = snap;
    }

    /// Alignment guides produced by the most recent pointer move.
    pub fn snap_guides(&self) -> &[SnapGuide] {
        &self.guides
    }

    pub fn tool(&self) -> ToolKind {
        self.tool
    }

    pub fn set_tool(&mut self, tool: ToolKind) {
        if tool != self.tool {
            self.cancel();
            self.tool = tool;
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
        self.guides.clear();
    }

    /// Pointer down in world coordinates.
    pub fn pointer_down(
        &mut self,
        document: &Document,
        selection: &mut Selection,
        point: Point2D,
        additive: bool,
    ) -> ToolOutcome {
        match self.tool {
            ToolKind::Hand => {
                self.drag = Some(Drag::Pan {
                    start: point,
                    last: point,
                });
                ToolOutcome::None
            }
            ToolKind::Select => {
                let hit = hit_test(document, point);
                if let Some(id) = hit {
                    if additive {
                        selection.toggle(id);
                    } else if !selection.contains(id) {
                        selection.select(id);
                    }
                    let selected = selected_roots(document, selection);
                    let (candidates, moving) = if self.snap.enabled {
                        snap_candidates(document, &selected)
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    self.guides.clear();
                    self.drag = Some(Drag::MoveNodes {
                        start: point,
                        origin: MoveOrigin::capture(document),
                        scene: Box::new(pg_model::collision::CollisionDrag::new(
                            document,
                            selected,
                            self.collision,
                        )),
                        candidates,
                        moving,
                    });
                    ToolOutcome::SelectionChanged
                } else {
                    if !additive {
                        selection.clear();
                    }
                    self.drag = Some(Drag::Marquee {
                        start: point,
                        additive,
                        index: Box::new(document.spatial().clone()),
                    });
                    ToolOutcome::SelectionChanged
                }
            }
        }
    }

    /// Pointer move in world coordinates. During a node drag this returns a
    /// live transform preview so the selection follows the cursor; the actual
    /// command is still produced only on pointer release.
    pub fn pointer_move(&mut self, point: Point2D) -> ToolOutcome {
        match self.drag.as_mut() {
            Some(Drag::Pan { last, .. }) => {
                *last = point;
                ToolOutcome::None
            }
            Some(Drag::MoveNodes {
                start,
                scene,
                candidates,
                moving,
                ..
            }) => {
                if point == *start {
                    self.guides.clear();
                    return ToolOutcome::PreviewTransform(Vec::new());
                }
                let proposed = start.vector_to(point);
                let snap_result = snap::snap_move(moving, candidates, proposed, self.snap);
                self.guides = snap_result.guides;
                let changes = scene.advance(snap_result.delta);
                let transforms: Vec<(NodeId, Transform2D)> =
                    changes.iter().map(|(&id, &t)| (id, t)).collect();
                if self.guides.is_empty() {
                    ToolOutcome::PreviewTransform(transforms)
                } else {
                    ToolOutcome::PreviewSnapped {
                        transforms,
                        guides: self.guides.clone(),
                    }
                }
            }
            Some(Drag::Marquee { .. }) | None => ToolOutcome::None,
        }
    }

    pub fn finish_moves(&mut self, point: Point2D) -> Option<Vec<MoveNodeRequest>> {
        if !matches!(self.drag, Some(Drag::MoveNodes { .. })) {
            return None;
        }
        let Some(Drag::MoveNodes {
            start,
            mut scene,
            candidates,
            moving,
            origin,
        }) = self.drag.take()
        else {
            return None;
        };
        self.guides.clear();
        if point == start {
            return Some(Vec::new());
        }
        let delta = snap::snap_move(&moving, &candidates, start.vector_to(point), self.snap).delta;
        Some(origin.requests(scene.advance(delta)))
    }

    /// Pointer up: finalize the drag and produce commands / selection changes.
    pub fn pointer_up(
        &mut self,
        document: &Document,
        selection: &mut Selection,
        point: Point2D,
        actor: pg_model::ActorId,
        transaction: TransactionId,
        sequence: &mut u64,
    ) -> ToolOutcome {
        if let Some(requests) = self.finish_moves(point) {
            return plan_moves(document, requests, actor, transaction, sequence);
        }
        self.guides.clear();
        let drag = self.drag.take();
        match drag {
            None => ToolOutcome::None,
            Some(Drag::Pan { start, last }) => {
                let world_delta = start - last;
                if world_delta.x.raw() == 0 && world_delta.y.raw() == 0 {
                    ToolOutcome::None
                } else {
                    ToolOutcome::CameraPan(world_delta)
                }
            }
            Some(Drag::Marquee {
                start,
                additive,
                index,
            }) => {
                let rect = rect_from_points(start, point);
                let ids = index
                    .query_rect(rect)
                    .into_iter()
                    .filter(|id| document.is_node_visible(*id));
                if additive {
                    for id in ids {
                        selection.add(id);
                    }
                } else {
                    selection.set(ids);
                }
                ToolOutcome::SelectionChanged
            }
            Some(Drag::MoveNodes { .. }) => unreachable!(),
        }
    }
}

fn selected_roots(
    document: &Document,
    selection: &Selection,
) -> std::collections::BTreeSet<NodeId> {
    selection
        .ids()
        .filter(|&id| document.is_node_visible(id))
        .filter(|&id| {
            !document
                .query_ancestors(id)
                .iter()
                .any(|&parent| selection.contains(parent))
        })
        .collect()
}

#[derive(Debug, Clone)]
struct MoveOrigin {
    operation_id: OperationId,
    document_id: pg_model::DocumentId,
    versions: std::collections::BTreeMap<NodeId, u64>,
}

impl MoveOrigin {
    fn capture(doc: &Document) -> Self {
        Self {
            operation_id: OperationId::new(),
            document_id: doc.id,
            versions: doc
                .nodes()
                .iter()
                .map(|(key, _)| {
                    let id = NodeId::from_u128(*key);
                    (id, doc.version_of(id))
                })
                .collect(),
        }
    }

    fn requests(
        self,
        changes: &std::collections::BTreeMap<NodeId, Transform2D>,
    ) -> Vec<MoveNodeRequest> {
        changes
            .iter()
            .map(|(&node_id, t)| MoveNodeRequest {
                operation_id: self.operation_id,
                document_id: self.document_id,
                node_id,
                expected_version: self.versions[&node_id],
                target: t.position,
            })
            .collect()
    }
}

pub fn shortcut_moves(
    document: &Document,
    selection: &Selection,
    delta: pg_geometry::Vector2D,
    options: pg_model::collision::CollisionOptions,
) -> Vec<MoveNodeRequest> {
    let selected = selected_roots(document, selection);
    if selected.is_empty() || delta == pg_geometry::Vector2D::ZERO {
        return vec![];
    }
    let mut scene = pg_model::collision::CollisionDrag::new(document, selected, options);
    let operation_id = OperationId::new();
    scene
        .advance(delta)
        .iter()
        .map(|(&node_id, t)| MoveNodeRequest {
            operation_id,
            document_id: document.id,
            node_id,
            expected_version: document.version_of(node_id),
            target: t.position,
        })
        .collect()
}

/// The host resolves the focused shortcut and supplies a movement in canvas units.
pub fn plan_move_shortcut(
    document: &Document,
    actor: pg_model::ActorId,
    operation_id: OperationId,
    node_id: NodeId,
    delta: pg_geometry::Vector2D,
) -> pg_error::AppResult<MoveNodeOutcome> {
    let node = document
        .nodes()
        .get(node_id)
        .ok_or(pg_model::MoveNodeError::UnknownNode(node_id))?;
    pg_model::plan_move_node(
        document,
        actor,
        MoveNodeRequest {
            operation_id,
            document_id: document.id,
            node_id,
            expected_version: document.version_of(node_id),
            target: node.transform.position.translate(delta),
        },
    )
}

/// Plan one drag transaction. Rejection leaves the sequence and document unchanged.
pub fn move_commands(
    document: &Document,
    moves: impl Iterator<Item = (NodeId, Transform2D)>,
    actor: pg_model::ActorId,
    transaction: TransactionId,
    sequence: &mut u64,
) -> ToolOutcome {
    let operation_id = OperationId::new();
    let requests = moves.map(|(id, transform)| MoveNodeRequest {
        operation_id,
        document_id: document.id,
        node_id: id,
        expected_version: document.version_of(id),
        target: transform.position,
    });
    plan_moves(document, requests, actor, transaction, sequence)
}

pub fn plan_moves(
    document: &Document,
    requests: impl IntoIterator<Item = MoveNodeRequest>,
    actor: pg_model::ActorId,
    transaction: TransactionId,
    sequence: &mut u64,
) -> ToolOutcome {
    let mut plans = Vec::new();
    for request in requests {
        match pg_model::plan_move_node(document, actor, request) {
            Ok(MoveNodeOutcome::Planned(plan)) => plans.push(*plan),
            Ok(MoveNodeOutcome::Unchanged { .. }) => {}
            Err(error) => {
                return ToolOutcome::Rejected {
                    code: error.code,
                    message: error.message,
                };
            }
        }
    }
    if plans.is_empty() {
        return ToolOutcome::None;
    }
    let commands = plans
        .into_iter()
        .map(|plan| {
            *sequence += 1;
            Command::new(
                EventId::new(),
                transaction,
                actor,
                Revision::new(*sequence, actor),
                vec![plan.read_set],
                plan.command,
            )
        })
        .collect();
    ToolOutcome::Commands(commands)
}

fn rect_from_points(a: Point2D, b: Point2D) -> Rect {
    let min = Point2D::new(a.x.min(b.x), a.y.min(b.y));
    let size = Size2D::new((b.x - a.x).abs(), (b.y - a.y).abs());
    Rect::new(min, size)
}

/// Collect visual rects for snapping: other visible nodes as candidates and
/// the moving nodes' own footprints. Group members are included; ancestors
/// are excluded so a container does not snap against its own children.
fn snap_candidates(
    document: &Document,
    selected: &std::collections::BTreeSet<NodeId>,
) -> (Vec<Rect>, Vec<Rect>) {
    let mut candidates = Vec::new();
    let bounds = |id| document.spatial().bounds_of(id).map(|bounds| bounds.rect);
    for (&key, node) in document.nodes().iter() {
        let id = NodeId::from_u128(key);
        if selected.contains(&id) || !document.is_node_visible(id) {
            continue;
        }
        if node.parent.is_some()
            && document
                .query_ancestors(id)
                .iter()
                .any(|parent| selected.contains(parent))
        {
            continue;
        }
        if pg_model::is_group(node)
            && selected
                .iter()
                .any(|&other| document.is_ancestor(id, other))
        {
            continue;
        }
        if let Some(rect) = bounds(id) {
            candidates.push(rect);
        }
    }
    let moving = selected.iter().copied().filter_map(bounds).collect();
    (candidates, moving)
}

pub fn hit_test(document: &Document, point: Point2D) -> Option<NodeId> {
    let mut hits = document.spatial().query_point(point);
    hits.reverse();
    hits.retain(|&id| document.is_node_visible(id));
    hits.iter().copied().find(|&id| {
        !pg_model::is_group_id(document, id)
            || !hits.iter().any(|&other| document.is_ancestor(id, other))
    })
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
