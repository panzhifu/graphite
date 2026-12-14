//! Tool state machine: turns pointer input into selection changes and commands.

use pg_geometry::{Point2D, Rect, Size2D};
use pg_model::{
    Command, Document, EventId, NodeId, ResolvedCommand, Revision, TransactionId, Transform2D,
};
use serde::{Deserialize, Serialize};

use crate::Selection;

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
    /// Screen-space pan delta produced by the Hand tool; the host applies it
    /// to its camera.
    CameraPan(pg_geometry::Vector2D),
}

#[derive(Debug, Clone, PartialEq)]
enum Drag {
    Marquee {
        start: Point2D,
        additive: bool,
    },
    MoveNodes {
        start: Point2D,
        originals: Vec<(NodeId, Transform2D)>,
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
}

impl Default for ToolState {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolState {
    pub fn new() -> Self {
        Self {
            tool: ToolKind::Select,
            drag: None,
        }
    }

    pub fn tool(&self) -> ToolKind {
        self.tool
    }

    pub fn set_tool(&mut self, tool: ToolKind) {
        if tool != self.tool {
            self.drag = None;
            self.tool = tool;
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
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
                    let originals = selection
                        .ids()
                        .filter_map(|id| document.nodes().get(id).map(|node| (id, node.transform)))
                        .collect();
                    self.drag = Some(Drag::MoveNodes {
                        start: point,
                        originals,
                    });
                    ToolOutcome::SelectionChanged
                } else {
                    if !additive {
                        selection.clear();
                    }
                    self.drag = Some(Drag::Marquee {
                        start: point,
                        additive,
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
            Some(Drag::MoveNodes { start, originals }) => {
                // `Point2D::Sub` is reversed (self.vector_to(rhs) = rhs - self),
                // so `start - point` is the forward drag delta.
                let delta = *start - point;
                let previews = originals
                    .iter()
                    .map(|(id, original)| {
                        (
                            *id,
                            Transform2D {
                                position: original.position + delta,
                                ..*original
                            },
                        )
                    })
                    .collect();
                ToolOutcome::PreviewTransform(previews)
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
            Some(Drag::Marquee { start, additive }) => {
                let rect = rect_from_points(start, point);
                let ids = document.query_rect(rect);
                if additive {
                    for id in ids {
                        selection.add(id);
                    }
                } else {
                    selection.set(ids);
                }
                ToolOutcome::SelectionChanged
            }
            Some(Drag::MoveNodes { start, originals }) => {
                let delta = start - point;
                if delta.x.is_zero() && delta.y.is_zero() {
                    return ToolOutcome::None;
                }
                // Final transforms of the nodes the user actually dragged.
                let moved: Vec<(NodeId, Transform2D)> = originals
                    .into_iter()
                    .map(|(id, original)| {
                        (
                            id,
                            Transform2D {
                                position: original.position + delta,
                                ..original
                            },
                        )
                    })
                    .collect();

                // Resolve overlaps by pushing non-related neighbours away.
                // Same algorithm as the live preview, committed in one
                // transaction so a drag is a single undo step.
                let mut final_positions: std::collections::BTreeMap<NodeId, Transform2D> =
                    moved.iter().cloned().collect();
                let dragged: std::collections::BTreeSet<NodeId> =
                    moved.iter().map(|(id, _)| *id).collect();
                for _ in 0..4 {
                    let mut pushes: Vec<(NodeId, Transform2D)> = Vec::new();
                    for (id, transform) in final_positions.iter() {
                        if !dragged.contains(id) {
                            continue; // only dragged nodes initiate pushes
                        }
                        let bounds = Rect::new(transform.position, transform.size);
                        for (other, push) in document.colliding_neighbors(*id, bounds) {
                            let base = final_positions
                                .get(&other)
                                .copied()
                                .or_else(|| document.nodes().get(other).map(|n| n.transform))
                                .unwrap_or(*transform);
                            pushes.push((
                                other,
                                Transform2D {
                                    position: base.position.translate(push),
                                    ..base
                                },
                            ));
                        }
                    }
                    if pushes.is_empty() {
                        break;
                    }
                    let mut changed = false;
                    for (id, transform) in pushes {
                        if final_positions.get(&id) != Some(&transform) {
                            final_positions.insert(id, transform);
                            changed = true;
                        }
                    }
                    if !changed {
                        break;
                    }
                }

                let commands: Vec<Command> = final_positions
                    .into_iter()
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
                ToolOutcome::Commands(commands)
            }
        }
    }
}

fn rect_from_points(a: Point2D, b: Point2D) -> Rect {
    let min = Point2D::new(a.x.min(b.x), a.y.min(b.y));
    let size = Size2D::new((b.x - a.x).abs(), (b.y - a.y).abs());
    Rect::new(min, size)
}

fn hit_test(document: &Document, point: Point2D) -> Option<NodeId> {
    let mut hits = document.spatial().query_point(point);
    hits.reverse();
    hits.into_iter().next()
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
}
