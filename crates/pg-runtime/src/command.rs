use pg_geometry::{Point2D, Size2D, Vector2D};
use pg_history::GraphChange;
use pg_model::{Edge, EdgeKind, GraphError, NodeId, NodeTypeId};
use serde_json::Value;
use thiserror::Error;

use crate::{CanvasEvent, Document};

#[derive(Debug, Clone, Error, PartialEq)]
pub enum CommandError {
    #[error("document not found: {0}")]
    DocumentNotFound(crate::DocumentId),
    #[error(transparent)]
    Graph(#[from] GraphError),
}

pub type CommandResult<T> = Result<T, CommandError>;

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasCommand {
    AddNode {
        kind: NodeTypeId,
        position: Point2D,
        size: Size2D,
        payload: Value,
    },
    RemoveNode {
        id: NodeId,
    },
    MoveNode {
        id: NodeId,
        to: Point2D,
    },
    ResizeNode {
        id: NodeId,
        to: Size2D,
    },
    SetPayload {
        id: NodeId,
        payload: Value,
    },
    AddEdge {
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
    },
    RemoveEdge {
        id: pg_model::EdgeId,
    },
    PanCamera {
        delta: Vector2D,
    },
    ZoomAt {
        screen_point: Point2D,
        factor: f32,
    },
    ZoomToFit,
}

struct CommandEffect {
    events: Vec<CanvasEvent>,
    change: Option<GraphChange>,
}

impl CanvasCommand {
    fn apply(self, document: &mut Document) -> CommandResult<CommandEffect> {
        match self {
            Self::AddNode {
                kind,
                position,
                size,
                payload,
            } => {
                let id = document
                    .graph_mut()
                    .add_node(kind.clone(), position, size, payload);
                let node = document
                    .graph()
                    .node(id)
                    .cloned()
                    .ok_or(GraphError::UnknownNode(id))?;
                Ok(CommandEffect {
                    events: vec![CanvasEvent::NodeAdded { id, kind }],
                    change: Some(GraphChange::AddNode { node }),
                })
            }
            Self::RemoveNode { id } => {
                let node = document
                    .graph()
                    .node(id)
                    .cloned()
                    .ok_or(GraphError::UnknownNode(id))?;
                let edges: Vec<Edge> = document.graph().edges_connected_to(id).cloned().collect();
                document.graph_mut().remove_node(id);
                Ok(CommandEffect {
                    events: vec![CanvasEvent::NodeRemoved { id }],
                    change: Some(GraphChange::RemoveNode { node, edges }),
                })
            }
            Self::MoveNode { id, to } => {
                let from = document
                    .graph()
                    .node(id)
                    .ok_or(GraphError::UnknownNode(id))?
                    .position;
                document.graph_mut().set_node_position(id, to)?;
                Ok(CommandEffect {
                    events: vec![CanvasEvent::NodeMoved { id, from, to }],
                    change: Some(GraphChange::MoveNode { id, from, to }),
                })
            }
            Self::ResizeNode { id, to } => {
                let from = document
                    .graph()
                    .node(id)
                    .ok_or(GraphError::UnknownNode(id))?
                    .size;
                document.graph_mut().resize_node(id, to)?;
                let payload = document
                    .graph()
                    .node(id)
                    .ok_or(GraphError::UnknownNode(id))?
                    .payload
                    .clone();
                Ok(CommandEffect {
                    events: vec![CanvasEvent::NodeResized { id, from, to }],
                    change: Some(GraphChange::EditPayload {
                        id,
                        from: payload.clone(),
                        to: payload,
                        from_size: from,
                        to_size: to,
                    }),
                })
            }
            Self::SetPayload { id, payload } => {
                let from = document
                    .graph()
                    .node(id)
                    .ok_or(GraphError::UnknownNode(id))?
                    .payload
                    .clone();
                let size = document
                    .graph()
                    .node(id)
                    .ok_or(GraphError::UnknownNode(id))?
                    .size;
                document.graph_mut().set_node_payload(id, payload.clone())?;
                Ok(CommandEffect {
                    events: vec![CanvasEvent::PayloadChanged { id }],
                    change: Some(GraphChange::EditPayload {
                        id,
                        from,
                        to: payload,
                        from_size: size,
                        to_size: size,
                    }),
                })
            }
            Self::AddEdge { from, to, kind } => {
                let id = document.graph_mut().add_edge(from, to, kind)?;
                let edge = document
                    .graph()
                    .edge(id)
                    .cloned()
                    .ok_or(GraphError::UnknownEdge(id))?;
                Ok(CommandEffect {
                    events: vec![CanvasEvent::EdgeAdded { id }],
                    change: Some(GraphChange::AddEdge { edge }),
                })
            }
            Self::RemoveEdge { id } => {
                let edge = document
                    .graph()
                    .edge(id)
                    .cloned()
                    .ok_or(GraphError::UnknownEdge(id))?;
                document.graph_mut().remove_edge(id);
                Ok(CommandEffect {
                    events: vec![CanvasEvent::EdgeRemoved { id }],
                    change: Some(GraphChange::RemoveEdge { edge }),
                })
            }
            Self::PanCamera { delta } => {
                document.pan_by_screen_delta(delta);
                Ok(CommandEffect {
                    events: vec![CanvasEvent::CameraChanged],
                    change: None,
                })
            }
            Self::ZoomAt {
                screen_point,
                factor,
            } => {
                document.zoom_at(screen_point, factor);
                Ok(CommandEffect {
                    events: vec![CanvasEvent::CameraChanged],
                    change: None,
                })
            }
            Self::ZoomToFit => {
                document.zoom_to_fit();
                Ok(CommandEffect {
                    events: vec![CanvasEvent::CameraChanged],
                    change: None,
                })
            }
        }
    }
}

pub struct CommandBus;

impl CommandBus {
    pub fn execute(
        document: &mut Document,
        command: CanvasCommand,
    ) -> CommandResult<Vec<CanvasEvent>> {
        let effect = command.apply(document)?;
        if let Some(change) = effect.change {
            document.history_mut().push(change);
        }
        document.mark_dirty();
        Ok(effect.events)
    }

    pub fn undo(document: &mut Document) -> CommandResult<Vec<CanvasEvent>> {
        let Some(changes) = document.history_mut().undo() else {
            return Ok(vec![]);
        };
        let mut events = Vec::new();
        for change in changes {
            change.revert(document.graph_mut());
            events.push(event_for_revert(&change));
        }
        document.mark_dirty();
        Ok(events)
    }

    pub fn redo(document: &mut Document) -> CommandResult<Vec<CanvasEvent>> {
        let Some(changes) = document.history_mut().redo() else {
            return Ok(vec![]);
        };
        let mut events = Vec::new();
        for change in changes {
            change.apply(document.graph_mut());
            events.push(event_for_apply(&change));
        }
        document.mark_dirty();
        Ok(events)
    }
}

fn event_for_apply(change: &GraphChange) -> CanvasEvent {
    match change {
        GraphChange::AddNode { node } => CanvasEvent::NodeAdded {
            id: node.id,
            kind: node.kind.clone(),
        },
        GraphChange::RemoveNode { node, .. } => CanvasEvent::NodeRemoved { id: node.id },
        GraphChange::MoveNode { id, from, to } => CanvasEvent::NodeMoved {
            id: *id,
            from: *from,
            to: *to,
        },
        GraphChange::EditPayload {
            id,
            from_size,
            to_size,
            ..
        } => {
            if from_size != to_size {
                CanvasEvent::NodeResized {
                    id: *id,
                    from: *from_size,
                    to: *to_size,
                }
            } else {
                CanvasEvent::PayloadChanged { id: *id }
            }
        }
        GraphChange::AddEdge { edge } => CanvasEvent::EdgeAdded { id: edge.id },
        GraphChange::RemoveEdge { edge } => CanvasEvent::EdgeRemoved { id: edge.id },
    }
}

fn event_for_revert(change: &GraphChange) -> CanvasEvent {
    match change {
        GraphChange::AddNode { node } => CanvasEvent::NodeRemoved { id: node.id },
        GraphChange::RemoveNode { node, edges } => {
            let _ = edges;
            CanvasEvent::NodeAdded {
                id: node.id,
                kind: node.kind.clone(),
            }
        }
        GraphChange::MoveNode { id, from, to } => CanvasEvent::NodeMoved {
            id: *id,
            from: *to,
            to: *from,
        },
        GraphChange::EditPayload {
            id,
            from_size,
            to_size,
            ..
        } => {
            if from_size != to_size {
                CanvasEvent::NodeResized {
                    id: *id,
                    from: *to_size,
                    to: *from_size,
                }
            } else {
                CanvasEvent::PayloadChanged { id: *id }
            }
        }
        GraphChange::AddEdge { edge } => CanvasEvent::EdgeRemoved { id: edge.id },
        GraphChange::RemoveEdge { edge } => CanvasEvent::EdgeAdded { id: edge.id },
    }
}
