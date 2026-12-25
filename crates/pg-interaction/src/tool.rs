//! Tool state machine: turns pointer input into selection changes and commands.

use pg_geometry::{Point2D, Rect, Size2D, Vector2D};
use pg_model::{
    Command, Document, EventId, MoveNodeOutcome, MoveNodeRequest, NodeId, OperationId, Revision,
    TransactionId, Transform2D, mindmap::SubtreeMove,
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
        scene: Box<pg_model::collision::CollisionDrag>,
        /// World-space footprints of other nodes captured at drag start.
        candidates: Vec<pg_geometry::Rect>,
        /// Original visual rects of the moving nodes.
        moving: Vec<pg_geometry::Rect>,
    },
    MoveSubtree {
        start: Point2D,
        preview_delta: Vector2D,
        root: NodeId,
        subtree: SubtreeMove,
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

    pub fn is_moving_subtree(&self) -> bool {
        matches!(self.drag, Some(Drag::MoveSubtree { .. }))
    }

    pub fn cancel(&mut self) {
        self.drag = None;
        self.guides.clear();
    }

    /// Only an explicit press on the single selected topic can start this
    /// gesture. Rejection leaves the selection intact and starts no fallback.
    pub fn begin_subtree_move(
        &mut self,
        document: &Document,
        layout: &Document,
        selection: &Selection,
        point: Point2D,
    ) -> bool {
        if self.tool != ToolKind::Select
            || self.is_dragging()
            || selection.len() != 1
            || document.id != layout.id
            || document.state_version() != layout.state_version()
        {
            return false;
        }
        let Some(root) = hit_test(layout, point).filter(|id| selection.contains(*id)) else {
            return false;
        };
        let Some(subtree) = SubtreeMove::new(document, root, layout.spatial()) else {
            return false;
        };
        self.guides.clear();
        self.drag = Some(Drag::MoveSubtree {
            start: point,
            preview_delta: Vector2D::ZERO,
            root,
            subtree,
        });
        true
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
                    let selected: std::collections::BTreeSet<NodeId> = selection
                        .ids()
                        .filter(|&id| document.is_node_visible(id))
                        .filter(|&id| {
                            !document
                                .query_ancestors(id)
                                .iter()
                                .any(|&parent| selection.contains(parent))
                        })
                        .collect();
                    let (candidates, moving) = if self.snap.enabled {
                        snap_candidates(document, &selected)
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    self.guides.clear();
                    self.drag = Some(Drag::MoveNodes {
                        start: point,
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
            Some(Drag::MoveSubtree {
                start,
                preview_delta,
                subtree,
                ..
            }) => {
                *preview_delta = start.vector_to(point);
                ToolOutcome::PreviewTransform(subtree.translated(*preview_delta))
            }
            Some(Drag::MoveNodes {
                start,
                scene,
                candidates,
                moving,
            }) => {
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
            Some(Drag::MoveSubtree {
                preview_delta,
                root,
                subtree,
                ..
            }) => {
                if !subtree.is_current(document)
                    || selection.len() != 1
                    || !selection.contains(root)
                {
                    return ToolOutcome::None;
                }
                // Panning or zooming can change the world point under a
                // stationary mouse. Commit exactly the last visible offset.
                let changes = subtree.translated(preview_delta);
                move_commands(document, changes.into_iter(), actor, transaction, sequence)
            }
            Some(Drag::MoveNodes {
                start,
                mut scene,
                candidates,
                moving,
            }) => {
                let proposed = start.vector_to(point);
                let snap_result = snap::snap_move(&moving, &candidates, proposed, self.snap);
                let changes = scene.advance(snap_result.delta);
                // Only positions belong to the gesture. Preserve authored sizes
                // even when the host used measured bounds for picking.
                let moves = changes.iter().filter_map(|(&id, t)| {
                    let original = document.nodes().get(id)?.transform;
                    (original.position != t.position).then_some((
                        id,
                        Transform2D {
                            position: t.position,
                            ..original
                        },
                    ))
                });
                move_commands(document, moves, actor, transaction, sequence)
            }
        }
    }
}

fn move_commands(
    document: &Document,
    moves: impl Iterator<Item = (NodeId, Transform2D)>,
    actor: pg_model::ActorId,
    transaction: TransactionId,
    sequence: &mut u64,
) -> ToolOutcome {
    let operation_id = OperationId::new();
    let mut plans = Vec::new();
    for (id, transform) in moves {
        let request = MoveNodeRequest {
            operation_id,
            document_id: document.id,
            node_id: id,
            expected_version: document.version_of(id),
            target: transform.position,
        };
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
