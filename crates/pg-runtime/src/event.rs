use pg_geometry::{Point2D, Size2D};
use pg_model::{EdgeId, EdgeKind, NodeId, NodeTypeId, PortId};
use serde_json::Value;

use crate::DocumentId;

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasEvent {
    DocumentCreated {
        id: DocumentId,
    },
    NodeAdded {
        id: NodeId,
        kind: NodeTypeId,
    },
    NodeRemoved {
        id: NodeId,
    },
    NodeMoved {
        id: NodeId,
        from: Point2D,
        to: Point2D,
    },
    NodeResized {
        id: NodeId,
        from: Size2D,
        to: Size2D,
    },
    PayloadChanged {
        id: NodeId,
    },
    EdgeAdded {
        id: EdgeId,
    },
    EdgeRemoved {
        id: EdgeId,
    },
    CameraChanged,
}

pub type EventHandler = Box<dyn FnMut(&CanvasEvent) + Send + Sync>;

#[derive(Default)]
pub struct EventBus {
    handlers: Vec<EventHandler>,
}

impl EventBus {
    pub fn subscribe(&mut self, handler: EventHandler) {
        self.handlers.push(handler);
    }

    pub fn emit(&mut self, event: CanvasEvent) {
        for handler in &mut self.handlers {
            handler(&event);
        }
    }

    pub fn handler_count(&self) -> usize {
        self.handlers.len()
    }

    pub fn clear(&mut self) {
        self.handlers.clear();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeView {
    pub id: NodeId,
    pub kind: NodeTypeId,
    pub position: Point2D,
    pub size: Size2D,
    pub title: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeView {
    pub id: EdgeId,
    pub from: NodeId,
    pub from_port: PortId,
    pub to: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GraphSnapshot {
    pub nodes: Vec<NodeView>,
    pub edges: Vec<EdgeView>,
}
