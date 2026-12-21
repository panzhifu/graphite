//! Per-tab canvas state snapshot.

use crate::app_state::{AppState, CreateKind};
use crate::event_feed::EventFeedLine;
use pg_history::DocumentHistory;
use pg_interaction::{Selection, ToolKind};
use pg_model::{Camera, Document, SyncCursor};

/// A saved snapshot of one canvas tab. The active tab's fields are mirrored
/// directly on `AppState` so the existing canvas/panel code needs no change.
#[derive(Clone)]
pub struct CanvasTabSnapshot {
    pub document: Document,
    pub history: DocumentHistory,
    pub selection: Selection,
    pub tool: ToolKind,
    pub create_kind: CreateKind,
    pub camera: Camera,
    pub title: String,
    pub dirty: bool,
    pub event_cursor: Option<SyncCursor>,
    pub event_feed: Vec<EventFeedLine>,
    pub last_event_change_count: u64,
}

impl CanvasTabSnapshot {
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self {
            document: state.engine.document().clone(),
            history: state.history.clone(),
            selection: state.selection.clone(),
            tool: state.tool.tool(),
            create_kind: state.create_kind,
            camera: state.camera.clone(),
            title: state.document_title.clone(),
            dirty: state.dirty,
            event_cursor: state.event_cursor,
            event_feed: state.event_feed.clone(),
            last_event_change_count: state.last_event_change_count,
        }
    }

    pub(crate) fn restore_into(self, state: &mut AppState) {
        state.engine.replace_document(self.document);
        state.history = self.history;
        state.selection = self.selection;
        state.set_tool(self.tool);
        state.create_kind = self.create_kind;
        state.camera = self.camera;

        state.document_title = self.title;
        state.dirty = self.dirty;
        state.event_cursor = self.event_cursor;
        state.event_feed = self.event_feed;
        state.last_event_change_count = self.last_event_change_count;
    }
}
