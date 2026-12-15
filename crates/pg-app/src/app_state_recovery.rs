//! Crash-recovery integration for the shared application state.

use crate::app_state::AppState;
use pg_storage::AutosaveStore;

pub fn has_snapshots(project: &pg_config::RecentProjectRef) -> bool {
    let store = AutosaveStore::new(std::path::Path::new(&project.path).join(".graphite/recovery"));
    store.list_recovery().is_ok_and(|items| {
        items
            .iter()
            .any(|entry| entry.project.to_string() == project.id)
    })
}

impl AppState {
    pub(crate) fn recovery_store(&self) -> AutosaveStore {
        if let Some(root) = self.project_store.folder_root() {
            return AutosaveStore::new(root.join(".graphite/recovery"));
        }
        AutosaveStore::new(
            self.project_store
                .projects_root()
                .with_file_name("recovery"),
        )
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
        state.autosave_all().unwrap();
        let root = state.project_store.folder_root().unwrap().to_owned();
        drop(state);
        let (store, manifest) = pg_storage::SqliteProjectStore::open_folder(&root).unwrap();
        let mut restarted = test_state();
        restarted.attach_folder(store, manifest, true).unwrap();
        restarted.recover_selected(&[canvas].into()).unwrap();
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
