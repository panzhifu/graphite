//! Per-tab canvas state snapshot.

use crate::app_state::{AppState, CreateKind};
use pg_history::DocumentHistory;
use pg_interaction::{Selection, ToolState};
use pg_model::{Camera, Document};

/// A saved snapshot of one canvas tab. The active tab's fields are mirrored
/// directly on `AppState` so the existing canvas/panel code needs no change.
#[derive(Clone)]
pub struct CanvasTabSnapshot {
    pub document: Document,
    pub history: DocumentHistory,
    pub selection: Selection,
    pub tool: ToolState,
    pub create_kind: CreateKind,
    pub create_start: Option<pg_model::Point2D>,
    pub camera: Camera,
    pub viewport: (f32, f32),
    pub title: String,
    pub dirty: bool,
}

impl CanvasTabSnapshot {
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self {
            document: state.document.clone(),
            history: state.history.clone(),
            selection: state.selection.clone(),
            tool: state.tool.clone(),
            create_kind: state.create_kind,
            create_start: state.create_start,
            camera: state.camera.clone(),
            viewport: state.viewport,
            title: state.document_title.clone(),
            dirty: state.dirty,
        }
    }

    pub(crate) fn restore_into(self, state: &mut AppState) {
        state.document = self.document;
        state.history = self.history;
        state.selection = self.selection;
        state.tool = self.tool;
        state.create_kind = self.create_kind;
        state.create_start = self.create_start;
        state.camera = self.camera;
        state.viewport = self.viewport;
        state.document_title = self.title;
        state.dirty = self.dirty;
    }
}
