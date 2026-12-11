use std::sync::atomic::{AtomicU64, Ordering};

use pg_geometry::{Point2D, Size2D, Vector2D};
use pg_model::{EdgeId, NodeId};

use crate::{CommandBus, CommandResult, Document, EventBus, GraphSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentId(u64);

impl DocumentId {
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for DocumentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_document_id() -> DocumentId {
    DocumentId::new(NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed))
}

#[derive(Default)]
pub struct CanvasApi {
    documents: Vec<Document>,
    active: Option<usize>,
    events: EventBus,
}

impl CanvasApi {
    pub fn create_document(&mut self) -> DocumentId {
        self.create_document_with_history_limit(pg_history::DEFAULT_HISTORY_LIMIT)
    }

    pub fn create_document_with_history_limit(&mut self, history_limit: usize) -> DocumentId {
        let id = next_document_id();
        self.documents
            .push(Document::with_history_limit(id, history_limit));
        self.active = Some(self.documents.len() - 1);
        self.events.emit(crate::CanvasEvent::DocumentCreated { id });
        id
    }

    pub fn remove_document(&mut self, id: DocumentId) {
        if let Some(index) = self
            .documents
            .iter()
            .position(|document| document.id() == id)
        {
            self.documents.remove(index);
            self.active = match self.active {
                Some(active) if active == index => self.documents.len().checked_sub(1),
                Some(active) if active > index => Some(active - 1),
                other => other,
            };
        }
    }

    pub fn set_active_document(&mut self, id: DocumentId) -> bool {
        match self
            .documents
            .iter()
            .position(|document| document.id() == id)
        {
            Some(index) => {
                self.active = Some(index);
                true
            }
            None => false,
        }
    }

    pub fn execute(
        &mut self,
        command: crate::CanvasCommand,
    ) -> CommandResult<Vec<crate::CanvasEvent>> {
        let document = self
            .active_document_mut()
            .ok_or(crate::CommandError::DocumentNotFound(DocumentId::new(0)))?;
        let events = CommandBus::execute(document, command)?;
        for event in &events {
            self.events.emit(event.clone());
        }
        Ok(events)
    }

    pub fn undo(&mut self) -> CommandResult<Vec<crate::CanvasEvent>> {
        let document = self
            .active_document_mut()
            .ok_or(crate::CommandError::DocumentNotFound(DocumentId::new(0)))?;
        let events = CommandBus::undo(document)?;
        for event in &events {
            self.events.emit(event.clone());
        }
        Ok(events)
    }

    pub fn redo(&mut self) -> CommandResult<Vec<crate::CanvasEvent>> {
        let document = self
            .active_document_mut()
            .ok_or(crate::CommandError::DocumentNotFound(DocumentId::new(0)))?;
        let events = CommandBus::redo(document)?;
        for event in &events {
            self.events.emit(event.clone());
        }
        Ok(events)
    }

    pub fn snapshot(&self) -> Option<GraphSnapshot> {
        self.active_document().map(Document::snapshot)
    }

    pub fn node_count(&self) -> usize {
        self.active_document()
            .map(Document::node_count)
            .unwrap_or(0)
    }

    pub fn edge_count(&self) -> usize {
        self.active_document()
            .map(Document::edge_count)
            .unwrap_or(0)
    }

    pub fn node_at(&self, point: Point2D) -> Option<NodeId> {
        self.active_document()
            .and_then(|document| document.node_at(point))
    }

    pub fn is_dirty(&self) -> bool {
        self.active_document().is_some_and(Document::is_dirty)
    }

    pub fn is_dirty_document(&self, id: DocumentId) -> bool {
        self.documents
            .iter()
            .find(|document| document.id() == id)
            .is_some_and(Document::is_dirty)
    }

    pub fn mark_saved(&mut self) {
        if let Some(document) = self.active_document_mut() {
            document.mark_saved();
        }
    }

    pub fn camera(&self) -> Option<&pg_camera::Camera> {
        self.active_document().map(Document::camera)
    }

    pub fn set_viewport(&mut self, size: Size2D) {
        if let Some(document) = self.active_document_mut() {
            document.set_viewport(size);
        }
    }

    pub fn screen_to_world(&self, point: Point2D) -> Option<Point2D> {
        self.active_document()
            .map(|document| document.screen_to_world(point))
    }

    pub fn world_to_screen(&self, point: Point2D) -> Option<Point2D> {
        self.active_document()
            .map(|document| document.world_to_screen(point))
    }

    pub fn subscribe(&mut self, handler: crate::EventHandler) {
        self.events.subscribe(handler);
    }

    pub fn event_handler_count(&self) -> usize {
        self.events.handler_count()
    }

    pub fn active_document(&self) -> Option<&Document> {
        self.active.and_then(|index| self.documents.get(index))
    }

    pub fn active_document_mut(&mut self) -> Option<&mut Document> {
        let index = self.active?;
        self.documents.get_mut(index)
    }

    pub fn load_graph(
        &mut self,
        nodes: Vec<pg_model::Node>,
        edges: Vec<pg_model::Edge>,
    ) -> CommandResult<()> {
        let document = self
            .active_document_mut()
            .ok_or(crate::CommandError::DocumentNotFound(DocumentId::new(0)))?;
        document.graph_mut().restore(nodes, edges);
        document.mark_dirty();
        Ok(())
    }

    pub fn restore_camera(&mut self, location: Point2D, scale: f32) {
        if let Some(document) = self.active_document_mut() {
            document.restore_camera(location, scale);
        }
    }

    pub fn reset_camera(&mut self) {
        if let Some(document) = self.active_document_mut() {
            document.reset_camera();
        }
    }

    pub fn start_history_group(&mut self) {
        if let Some(document) = self.active_document_mut() {
            document.start_history_group();
        }
    }

    pub fn end_history_group(&mut self) {
        if let Some(document) = self.active_document_mut() {
            document.end_history_group();
        }
    }

    pub fn pan_by_screen_delta(&mut self, delta: Vector2D) {
        if let Some(document) = self.active_document_mut() {
            document.pan_by_screen_delta(delta);
        }
    }

    pub fn zoom_at(&mut self, screen_point: Point2D, factor: f32) {
        if let Some(document) = self.active_document_mut() {
            document.zoom_at(screen_point, factor);
        }
    }

    pub fn zoom_to_fit(&mut self) {
        if let Some(document) = self.active_document_mut() {
            document.zoom_to_fit();
        }
    }

    pub fn graph(&self) -> Option<&pg_model::Graph> {
        self.active_document().map(Document::graph)
    }

    pub fn node(&self, id: NodeId) -> Option<&pg_model::Node> {
        self.active_document()
            .and_then(|document| document.node(id))
    }

    pub fn nodes(&self) -> Option<impl Iterator<Item = &pg_model::Node>> {
        self.active_document().map(Document::nodes)
    }

    pub fn edges(&self) -> Option<impl Iterator<Item = &pg_model::Edge>> {
        self.active_document().map(Document::edges)
    }

    pub fn edge(&self, id: EdgeId) -> Option<&pg_model::Edge> {
        self.active_document()
            .and_then(|document| document.edge(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CanvasCommand, CanvasEvent};
    use pg_geometry::{Point2D, Size2D};
    use pg_model::{DEFAULT_NODE_SIZE, EdgeKind, NodeTypeId, TextPayload};

    fn add_node(api: &mut CanvasApi, text: &str, x: f32) -> NodeId {
        api.execute(CanvasCommand::AddNode {
            kind: NodeTypeId::text(),
            position: Point2D::new(x, 0.0),
            size: DEFAULT_NODE_SIZE,
            payload: TextPayload::new(text).to_value(),
        })
        .expect("add node");
        api.nodes()
            .expect("nodes")
            .map(|node| node.id)
            .max()
            .expect("new node")
    }

    #[test]
    fn commands_update_snapshot_and_emit_events() {
        let mut api = CanvasApi::default();
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = events.clone();
        api.subscribe(Box::new(move |event| {
            if let Ok(mut events) = captured.lock() {
                events.push(event.clone());
            }
        }));
        let document_id = api.create_document();
        assert_eq!(
            events.lock().unwrap().first(),
            Some(&CanvasEvent::DocumentCreated { id: document_id })
        );

        add_node(&mut api, "a", 0.0);
        assert_eq!(api.node_count(), 1);
        let node_id = api.snapshot().unwrap().nodes[0].id;
        assert!(events.lock().unwrap().contains(&CanvasEvent::NodeAdded {
            id: node_id,
            kind: NodeTypeId::text(),
        }));
        assert!(api.is_dirty());
    }

    #[test]
    fn documents_are_isolated_and_dirty_is_tracked_per_document() {
        let mut api = CanvasApi::default();
        let first = api.create_document();
        add_node(&mut api, "first", 0.0);
        assert!(api.is_dirty_document(first));
        api.mark_saved();
        assert!(!api.is_dirty_document(first));

        let second = api.create_document();
        assert_eq!(api.node_count(), 0);
        add_node(&mut api, "second", 0.0);
        assert!(api.is_dirty_document(second));
        assert!(!api.is_dirty_document(first));

        assert!(api.set_active_document(first));
        assert_eq!(api.node_count(), 1);
        assert_eq!(api.snapshot().expect("snapshot").nodes[0].title, "");
    }

    #[test]
    fn undo_and_redo_restore_graph() {
        let mut api = CanvasApi::default();
        api.create_document();
        let a = add_node(&mut api, "a", 0.0);
        let b = add_node(&mut api, "b", 200.0);

        api.execute(CanvasCommand::AddEdge {
            from: a,
            to: b,
            kind: EdgeKind::Line,
        })
        .expect("add edge");
        assert_eq!(api.edge_count(), 1);

        api.execute(CanvasCommand::MoveNode {
            id: a,
            to: Point2D::new(50.0, 60.0),
        })
        .expect("move node");

        api.undo().expect("undo");
        assert_ne!(
            api.snapshot().unwrap().nodes[0].position,
            Point2D::new(50.0, 60.0)
        );
        api.undo().expect("undo");
        assert_eq!(api.edge_count(), 0);

        api.redo().expect("redo");
        assert_eq!(api.edge_count(), 1);
    }

    #[test]
    fn resize_and_payload_commands_share_history_payload() {
        let mut api = CanvasApi::default();
        api.create_document();
        let id = add_node(&mut api, "a", 0.0);
        let size = Size2D::new(300.0, 100.0);

        api.execute(CanvasCommand::ResizeNode { id, to: size })
            .expect("resize");
        api.execute(CanvasCommand::SetPayload {
            id,
            payload: TextPayload::new("changed").to_value(),
        })
        .expect("set payload");

        api.undo().expect("undo");
        assert_eq!(
            api.snapshot().unwrap().nodes[0].size,
            Size2D::new(300.0, 100.0)
        );
        api.undo().expect("undo");
        assert_eq!(
            api.snapshot().unwrap().nodes[0].payload,
            TextPayload::new("a").to_value()
        );
        assert_eq!(api.snapshot().unwrap().nodes[0].size, DEFAULT_NODE_SIZE);
    }
}
