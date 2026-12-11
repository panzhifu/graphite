use pg_camera::Camera;
use pg_geometry::{Point2D, Rect, Size2D, Vector2D};
use pg_history::{GraphChange, UndoHistory, create_history};
use pg_model::{Graph, NodeId};

use crate::{DocumentId, EdgeView, GraphSnapshot, NodeView};

pub struct Document {
    id: DocumentId,
    graph: Graph,
    camera: Camera,
    history: UndoHistory<GraphChange>,
    dirty: bool,
}

impl Document {
    pub fn new(id: DocumentId) -> Self {
        Self::with_history_limit(id, pg_history::DEFAULT_HISTORY_LIMIT)
    }

    pub fn with_history_limit(id: DocumentId, history_limit: usize) -> Self {
        Self {
            id,
            graph: Graph::new(),
            camera: Camera::new(),
            history: create_history().max_undos(history_limit),
            dirty: false,
        }
    }

    pub fn id(&self) -> DocumentId {
        self.id
    }

    pub fn camera(&self) -> &Camera {
        &self.camera
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    pub fn set_viewport(&mut self, size: Size2D) {
        self.camera.set_viewport(size);
    }

    pub fn snapshot(&self) -> GraphSnapshot {
        GraphSnapshot {
            nodes: self
                .graph
                .nodes()
                .map(|node| NodeView {
                    id: node.id,
                    kind: node.kind.clone(),
                    position: node.position,
                    size: node.size,
                    title: node.title.clone(),
                    payload: node.payload.clone(),
                })
                .collect(),
            edges: self
                .graph
                .edges()
                .map(|edge| EdgeView {
                    id: edge.id,
                    from: edge.from,
                    from_port: edge.from_port.clone(),
                    to: edge.to,
                    to_port: edge.to_port.clone(),
                    kind: edge.kind,
                })
                .collect(),
        }
    }

    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    pub fn edge_count(&self) -> usize {
        self.graph.edge_count()
    }

    pub fn node_at(&self, point: Point2D) -> Option<NodeId> {
        self.graph.node_at(point)
    }

    pub fn node(&self, id: NodeId) -> Option<&pg_model::Node> {
        self.graph.node(id)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &pg_model::Node> {
        self.graph.nodes()
    }

    pub fn edges(&self) -> impl Iterator<Item = &pg_model::Edge> {
        self.graph.edges()
    }

    pub fn edge(&self, id: pg_model::EdgeId) -> Option<&pg_model::Edge> {
        self.graph.edge(id)
    }

    pub fn bounding_rect(&self) -> Option<Rect> {
        self.graph.bounding_rect()
    }

    pub fn screen_to_world(&self, point: Point2D) -> Point2D {
        self.camera.view_to_world(point)
    }

    pub fn world_to_screen(&self, point: Point2D) -> Point2D {
        self.camera.world_to_view(point)
    }

    pub fn pan_by_screen_delta(&mut self, delta: Vector2D) {
        self.camera.pan_by_screen_delta(delta);
        self.dirty = true;
    }

    pub fn zoom_at(&mut self, screen_point: Point2D, factor: f32) {
        self.camera.zoom_at_screen(screen_point, factor);
        self.dirty = true;
    }

    pub fn zoom_to_fit(&mut self) {
        if let Some(bounds) = self.graph.bounding_rect() {
            self.camera.zoom_to_fit(bounds);
            self.dirty = true;
        }
    }

    pub fn restore_camera(&mut self, location: Point2D, scale: f32) {
        self.camera.restore_state(location, scale);
    }

    pub fn reset_camera(&mut self) {
        self.camera.reset();
        self.dirty = true;
    }

    pub fn start_history_group(&mut self) {
        self.history.start_grouping();
    }

    pub fn end_history_group(&mut self) {
        self.history.end_grouping();
    }

    pub(crate) fn graph(&self) -> &Graph {
        &self.graph
    }

    pub(crate) fn graph_mut(&mut self) -> &mut Graph {
        &mut self.graph
    }

    pub(crate) fn history_mut(&mut self) -> &mut UndoHistory<GraphChange> {
        &mut self.history
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }
}
