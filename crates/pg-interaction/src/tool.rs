//! Tool state machine: turns pointer input into selection changes and commands.

use pg_geometry::{Point2D, Rect, Size2D, Vector2D};
use pg_model::{
    Command, Document, EventId, NodeId, ResolvedCommand, Revision, TransactionId, Transform2D,
    mindmap::SubtreeMove,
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
                    .filter(|id| visible(document, *id));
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
                move_commands(changes.into_iter(), actor, transaction, sequence)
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
                move_commands(moves, actor, transaction, sequence)
            }
        }
    }
}

fn move_commands(
    moves: impl Iterator<Item = (NodeId, Transform2D)>,
    actor: pg_model::ActorId,
    transaction: TransactionId,
    sequence: &mut u64,
) -> ToolOutcome {
    let commands: Vec<_> = moves
        .map(|(id, transform)| {
            *sequence += 1;
            Command::new(
                EventId::new(),
                transaction,
                actor,
                Revision::new(*sequence, actor),
                vec![],
                ResolvedCommand::SetTransform { id, transform },
            )
        })
        .collect();
    if commands.is_empty() {
        ToolOutcome::None
    } else {
        ToolOutcome::Commands(commands)
    }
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
        if selected.contains(&id) || !visible(document, id) {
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

fn visible(document: &Document, id: NodeId) -> bool {
    document
        .nodes()
        .get(id)
        .is_some_and(|n| !n.flags.contains(pg_model::NodeFlags::HIDDEN))
}

pub fn hit_test(document: &Document, point: Point2D) -> Option<NodeId> {
    let mut hits = document.spatial().query_point(point);
    hits.reverse();
    hits.retain(|&id| visible(document, id));
    hits.iter().copied().find(|&id| {
        !pg_model::is_group_id(document, id)
            || !hits.iter().any(|&other| document.is_ancestor(id, other))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, ActorId, AttrValue, Attributes, Decision, DocumentId, KindId, Policy, Principal,
        PrincipalKind,
    };

    fn document_with_two_nodes() -> Document {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("test".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create],
        });
        let tx = TransactionId::from_u128(1);
        document
            .commit(pg_model::Transaction::new(
                tx,
                actor,
                vec![
                    Command::new(
                        EventId::new(),
                        tx,
                        actor,
                        Revision::new(1, actor),
                        vec![],
                        ResolvedCommand::AddNode {
                            id: NodeId::from_u128(1),
                            kind: KindId::from_u128(1),
                            parent: None,
                            position: 0,
                            transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
                        },
                    ),
                    Command::new(
                        EventId::new(),
                        tx,
                        actor,
                        Revision::new(2, actor),
                        vec![],
                        ResolvedCommand::AddNode {
                            id: NodeId::from_u128(2),
                            kind: KindId::from_u128(1),
                            parent: None,
                            position: 1,
                            transform: Transform2D::at(50.0, 50.0, 10.0, 10.0),
                        },
                    ),
                ],
            ))
            .unwrap();
        document
    }

    #[test]
    fn click_selects_node() {
        let document = document_with_two_nodes();
        let mut selection = Selection::new();
        let mut tool = ToolState::new();
        let outcome = tool.pointer_down(
            &document,
            &mut selection,
            Point2D::from_f64(5.0, 5.0),
            false,
        );
        assert_eq!(outcome, ToolOutcome::SelectionChanged);
        assert_eq!(selection.to_vec(), vec![NodeId::from_u128(1)]);
    }

    #[test]
    fn marquee_selects_intersecting_nodes() {
        let document = document_with_two_nodes();
        let mut selection = Selection::new();
        let mut tool = ToolState::new();
        tool.pointer_down(
            &document,
            &mut selection,
            Point2D::from_f64(-1.0, -1.0),
            false,
        );
        tool.pointer_up(
            &document,
            &mut selection,
            Point2D::from_f64(60.0, 60.0),
            ActorId::from_u128(1),
            TransactionId::from_u128(2),
            &mut 0,
        );
        assert_eq!(
            selection.to_vec(),
            vec![NodeId::from_u128(1), NodeId::from_u128(2)]
        );
    }

    #[test]
    fn subtree_move_requires_a_single_hit_and_a_current_document() {
        let mut doc = document_with_two_nodes();
        let root = NodeId::from_u128(1);
        let child = NodeId::from_u128(2);
        let actor = ActorId::from_u128(1);
        let connect = |doc: &mut Document, kind| {
            let tx = TransactionId::new();
            let command = Command::new(
                EventId::new(),
                tx,
                actor,
                doc.revision_for(actor),
                vec![],
                ResolvedCommand::AddEdge {
                    id: pg_model::EdgeId::new(),
                    kind,
                    source: root,
                    target: child,
                },
            );
            doc.commit(pg_model::Transaction::new(tx, actor, vec![command]))
                .unwrap();
        };
        connect(&mut doc, pg_model::mindmap::BRANCH);
        let mut selection = Selection::new();
        let mut tool = ToolState::new();
        let start = Point2D::from_f64(5., 5.);
        let end = Point2D::from_f64(55., 5.);
        assert!(!tool.begin_subtree_move(&doc, &doc, &selection, start));
        selection.select(root);
        assert!(!tool.begin_subtree_move(&doc, &doc, &selection, end));
        selection.add(child);
        assert!(!tool.begin_subtree_move(&doc, &doc, &selection, start));
        selection.select(root);
        tool.set_tool(ToolKind::Hand);
        assert!(!tool.begin_subtree_move(&doc, &doc, &selection, start));
        tool.set_tool(ToolKind::Select);
        assert!(tool.begin_subtree_move(&doc, &doc, &selection, start));
        assert!(tool.is_moving_subtree());
        tool.pointer_move(end);
        assert_eq!(
            tool.pointer_move(start),
            ToolOutcome::PreviewTransform(vec![])
        );
        let mut sequence = doc.lamport();
        let initial = sequence;
        assert_eq!(
            tool.pointer_up(
                &doc,
                &mut selection,
                start,
                actor,
                TransactionId::new(),
                &mut sequence
            ),
            ToolOutcome::None
        );
        let layout = doc.clone();
        assert!(tool.begin_subtree_move(&doc, &layout, &selection, start));
        tool.pointer_move(end);
        connect(&mut doc, KindId::from_u128(1));
        assert_eq!(
            tool.pointer_up(
                &doc,
                &mut selection,
                end,
                actor,
                TransactionId::new(),
                &mut sequence
            ),
            ToolOutcome::None
        );
        assert!(!tool.begin_subtree_move(&doc, &layout, &selection, start));
        assert!(!tool.is_dragging());
        assert_eq!(selection.to_vec(), [root]);
        assert_eq!(sequence, initial);
    }

    #[test]
    fn drag_produces_transform_commands() {
        let document = document_with_two_nodes();
        let mut selection = Selection::new();
        let mut tool = ToolState::new();
        let actor = ActorId::from_u128(1);
        tool.pointer_down(
            &document,
            &mut selection,
            Point2D::from_f64(5.0, 5.0),
            false,
        );
        let outcome = tool.pointer_up(
            &document,
            &mut selection,
            Point2D::from_f64(25.0, 35.0),
            actor,
            TransactionId::from_u128(3),
            &mut 0,
        );
        let ToolOutcome::Commands(commands) = outcome else {
            panic!("expected move commands");
        };
        assert_eq!(commands.len(), 1);
        match &commands[0].payload {
            ResolvedCommand::SetTransform { id, transform } => {
                assert_eq!(*id, NodeId::from_u128(1));
                assert_eq!(transform.position, Point2D::from_f64(20.0, 30.0));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn drag_preview_follows_pointer_without_mutating_document() {
        let document = document_with_two_nodes();
        let original = document
            .nodes()
            .get(NodeId::from_u128(1))
            .unwrap()
            .transform;
        let mut selection = Selection::new();
        let mut tool = ToolState::new();
        tool.pointer_down(
            &document,
            &mut selection,
            Point2D::from_f64(5.0, 5.0),
            false,
        );

        let outcome = tool.pointer_move(Point2D::from_f64(25.0, 35.0));
        let ToolOutcome::PreviewTransform(previews) = outcome else {
            panic!("expected preview transforms");
        };
        assert_eq!(previews.len(), 1);
        let (id, transform) = previews[0];
        assert_eq!(id, NodeId::from_u128(1));
        assert_eq!(transform.position, Point2D::from_f64(20.0, 30.0));
        // The committed document is untouched during preview.
        assert_eq!(
            document
                .nodes()
                .get(NodeId::from_u128(1))
                .unwrap()
                .transform,
            original
        );
    }

    #[test]
    fn hand_tool_produces_camera_pan() {
        let document = document_with_two_nodes();
        let mut selection = Selection::new();
        let mut tool = ToolState::new();
        tool.set_tool(ToolKind::Hand);
        tool.pointer_down(
            &document,
            &mut selection,
            Point2D::from_f64(100.0, 100.0),
            false,
        );
        tool.pointer_move(Point2D::from_f64(120.0, 90.0));
        let outcome = tool.pointer_up(
            &document,
            &mut selection,
            Point2D::from_f64(120.0, 90.0),
            ActorId::from_u128(1),
            TransactionId::from_u128(9),
            &mut 0,
        );
        assert_eq!(
            outcome,
            ToolOutcome::CameraPan(pg_geometry::Vector2D::from_f64(20.0, -10.0))
        );
    }

    #[test]
    fn fast_drag_keeps_pushed_neighbour_on_retreat_and_release() {
        let mut doc = document_with_two_nodes();
        let b = NodeId::from_u128(2);
        doc.preview_transform(b, Transform2D::at(50., 0., 10., 10.));
        let mut tool = ToolState::new();
        // This test verifies collision propagation, not snapping.
        tool.set_snap_settings(crate::snap::SnapSettings {
            enabled: false,
            ..Default::default()
        });
        let mut selection = Selection::new();
        tool.pointer_down(&doc, &mut selection, Point2D::from_f64(5., 5.), false);
        tool.pointer_move(Point2D::from_f64(105., 5.));
        let end = Point2D::from_f64(25., 5.);
        let ToolOutcome::PreviewTransform(preview) = tool.pointer_move(end) else {
            panic!()
        };
        assert!(
            preview
                .iter()
                .any(|(id, t)| *id == b && t.position.x.to_f64() == 110.)
        );
        let ToolOutcome::Commands(commands) = tool.pointer_up(
            &doc,
            &mut selection,
            end,
            ActorId::from_u128(1),
            TransactionId::new(),
            &mut 0,
        ) else {
            panic!()
        };
        assert_eq!(commands.len(), preview.len());
        for cmd in commands {
            let ResolvedCommand::SetTransform { id, transform } = cmd.payload else {
                panic!()
            };
            assert!(preview.contains(&(id, transform)));
        }
    }
}
