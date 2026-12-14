//! Crash-recovery integration for the shared application state.

use crate::app_state::{AppState, short_document_id};
use pg_history::DocumentHistory;
use pg_interaction::{Selection, ToolState};

impl AppState {
    /// Write a crash-recovery snapshot for the open canvas. Does not clear the
    /// canonical dirty flag: only an explicit save does that.
    pub fn autosave_active(&self, store: &pg_storage::AutosaveStore) -> Result<(), String> {
        let Some(project) = self.project_id else {
            return Ok(());
        };
        store.save_recovery(project, self.document.id, &self.document)?;
        Ok(())
    }

    /// Load a recovery snapshot into the active canvas without overwriting the
    /// canonical file; an explicit save is still required for that.
    pub fn restore_recovery(&mut self, document: pg_model::Document) {
        self.document = document;
        self.history = DocumentHistory::new();
        self.selection = Selection::new();
        self.tool = ToolState::with_collision_options(self.collision_options);
        self.resize = None;
        self.slider = None;
        self.edit_error = None;
        self.wiring = Default::default();
        self.preview_transforms.clear();
        self.dirty = true;
        self.document_title = format!(
            "Recovered · {}",
            short_document_id(&self.document.id.to_string())
        );
        self.tabs = vec![crate::canvas_tab::CanvasTabSnapshot::from_state(self)];
        self.active_tab = 0;
    }
}
