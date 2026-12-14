//! Crash-recovery integration for the shared application state.

use crate::app_state::{AppState, short_document_id};
use pg_model::{Document, ProjectId};
use pg_storage::AutosaveStore;

impl AppState {
    pub(crate) fn recovery_store(&self) -> AutosaveStore {
        AutosaveStore::new(
            self.project_store
                .projects_root()
                .with_file_name("recovery"),
        )
    }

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
    pub fn restore_recovery(
        &mut self,
        project: ProjectId,
        mut document: Document,
    ) -> Result<(), String> {
        let manifest = self.project_store.open_project(project)?;
        if !manifest.canvas_ids.contains(&document.id) {
            return Err("recovery canvas does not belong to this project".into());
        }
        document.set_local_actor(self.actor);
        self.project_id = Some(project);
        self.project = Some(manifest);
        self.document = document;
        self.reset_canvas_state();
        self.dirty = true;
        self.show_welcome = false;
        self.document_title = format!(
            "Recovered · {}",
            short_document_id(&self.document.id.to_string())
        );
        self.tabs = vec![crate::canvas_tab::CanvasTabSnapshot::from_state(self)];
        self.active_tab = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app_state::tests::test_state;
    use pg_model::{KindId, Point2D};

    #[test]
    fn recovered_media_saves_to_the_original_canvas_only_after_explicit_save() {
        let mut state = test_state();
        state.create_project("recovery-test").unwrap();
        let project = state.project_id.unwrap();
        let canvas = state.document.id;
        let recovery = state.recovery_store();
        let asset = state.document.assets_mut().put("video/mp4", b"clip");
        let video = state.create_media_node(
            KindId::from_u128(crate::node_registry::MEDIA_VIDEO),
            &asset.hash,
            &asset.mime,
            Point2D::ORIGIN,
            None,
        );
        state.autosave_active(&recovery).unwrap();
        let saved = recovery.load_recovery(project, canvas).unwrap();
        let mut restarted = crate::app_state::AppState::new_with_store(state.project_store);
        restarted.restore_recovery(project, saved).unwrap();
        assert_eq!(restarted.project_id, Some(project));
        assert_eq!(restarted.document.local_actor(), restarted.actor);
        assert!(restarted.dirty);
        assert!(!restarted.show_welcome);
        assert!(
            !restarted
                .project_store
                .load_canvas(project, canvas)
                .unwrap()
                .nodes()
                .contains(video)
        );
        assert_eq!(recovery.list_recovery().unwrap().len(), 1);
        restarted.save();
        let restored = restarted
            .project_store
            .load_canvas(project, canvas)
            .unwrap();
        assert!(restored.nodes().contains(video));
        assert_eq!(restored.assets().mime_of(&asset.hash), Some("video/mp4"));
        assert!(recovery.list_recovery().unwrap().is_empty());
    }
}
