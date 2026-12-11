use std::collections::HashMap;

use pg_model::{Graph, Node, NodeId};
use pg_runtime::{CanvasApi, CanvasCommand, CanvasEvent, DocumentId};

pub(crate) struct RuntimeState {
    api: CanvasApi,
    document_for_tab: HashMap<u64, DocumentId>,
}

impl RuntimeState {
    pub(crate) fn new() -> Self {
        Self {
            api: CanvasApi::default(),
            document_for_tab: HashMap::new(),
        }
    }

    pub(crate) fn create_document(&mut self, history_limit: usize) -> DocumentId {
        self.api.create_document_with_history_limit(history_limit)
    }

    pub(crate) fn bind_document(&mut self, tab_id: u64, id: DocumentId) {
        self.document_for_tab.insert(tab_id, id);
        self.api.set_active_document(id);
    }

    pub(crate) fn remove_document(&mut self, tab_id: u64) {
        if let Some(id) = self.document_for_tab.remove(&tab_id) {
            self.api.remove_document(id);
        }
    }

    pub(crate) fn set_active_tab(&mut self, tab_id: u64) -> bool {
        let Some(id) = self.document_for_tab.get(&tab_id) else {
            return false;
        };
        self.api.set_active_document(*id)
    }

    pub(crate) fn execute(
        &mut self,
        command: CanvasCommand,
    ) -> pg_runtime::CommandResult<Vec<CanvasEvent>> {
        self.api.execute(command)
    }

    pub(crate) fn load_graph(
        &mut self,
        nodes: Vec<pg_model::Node>,
        edges: Vec<pg_model::Edge>,
    ) -> pg_runtime::CommandResult<()> {
        self.api.load_graph(nodes, edges)
    }

    pub(crate) fn restore_camera(&mut self, location: pg_geometry::Point2D, scale: f32) {
        self.api.restore_camera(location, scale);
    }

    pub(crate) fn reset_camera(&mut self) {
        self.api.reset_camera();
    }

    pub(crate) fn start_history_group(&mut self) {
        self.api.start_history_group();
    }

    pub(crate) fn end_history_group(&mut self) {
        self.api.end_history_group();
    }

    pub(crate) fn pan_by_screen_delta(&mut self, delta: pg_geometry::Vector2D) {
        self.api.pan_by_screen_delta(delta);
    }

    pub(crate) fn zoom_at(&mut self, screen_point: pg_geometry::Point2D, factor: f32) {
        self.api.zoom_at(screen_point, factor);
    }

    pub(crate) fn zoom_to_fit(&mut self) {
        self.api.zoom_to_fit();
    }

    pub(crate) fn screen_to_world(&self, point: pg_geometry::Point2D) -> pg_geometry::Point2D {
        self.api.screen_to_world(point).unwrap_or(point)
    }

    pub(crate) fn world_to_screen(&self, point: pg_geometry::Point2D) -> pg_geometry::Point2D {
        self.api.world_to_screen(point).unwrap_or(point)
    }

    pub(crate) fn node_count(&self) -> usize {
        self.api.node_count()
    }

    pub(crate) fn mark_saved(&mut self) {
        self.api.mark_saved();
    }

    pub(crate) fn is_dirty_for(&self, tab_id: u64) -> bool {
        self.document_for_tab
            .get(&tab_id)
            .copied()
            .is_some_and(|id| self.api.is_dirty_document(id))
    }

    pub(crate) fn graph(&self) -> &Graph {
        self.api.graph().expect("active runtime document")
    }

    pub(crate) fn node(&self, id: NodeId) -> Option<&Node> {
        self.api.node(id)
    }

    pub(crate) fn undo(&mut self) -> pg_runtime::CommandResult<Vec<CanvasEvent>> {
        self.api.undo()
    }

    pub(crate) fn redo(&mut self) -> pg_runtime::CommandResult<Vec<CanvasEvent>> {
        self.api.redo()
    }

    pub(crate) fn camera(&self) -> &pg_camera::Camera {
        self.api.camera().expect("active runtime document")
    }

    pub(crate) fn bounding_rect(&self) -> Option<pg_geometry::Rect> {
        self.api
            .active_document()
            .and_then(|document| document.bounding_rect())
    }

    pub(crate) fn node_at(&self, point: pg_geometry::Point2D) -> Option<NodeId> {
        self.api.node_at(point)
    }

    pub(crate) fn set_viewport(&mut self, size: pg_geometry::Size2D) {
        self.api.set_viewport(size);
    }
}

#[cfg(test)]
mod tests {
    use pg_geometry::Point2D;
    use pg_model::{DEFAULT_NODE_SIZE, NodeTypeId, TextPayload};

    use super::*;

    #[test]
    fn tab_bindings_select_the_matching_runtime_document() {
        let mut state = RuntimeState::new();
        let first = state.create_document(200);
        state.bind_document(7, first);
        assert!(!state.is_dirty_for(7));

        state
            .execute(CanvasCommand::AddNode {
                kind: NodeTypeId::text(),
                position: Point2D::new(0.0, 0.0),
                size: DEFAULT_NODE_SIZE,
                payload: TextPayload::new("first").to_value(),
            })
            .expect("add node");
        assert!(state.is_dirty_for(7));

        let second = state.create_document(200);
        state.bind_document(8, second);
        assert_eq!(state.node_count(), 0);
        assert!(state.is_dirty_for(7));
        assert!(!state.is_dirty_for(8));

        assert!(state.set_active_tab(7));
        assert_eq!(state.node_count(), 1);
    }
}
