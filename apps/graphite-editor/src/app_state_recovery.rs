//! Crash-recovery snapshot storage integration for the shared application state.

use crate::app_state::AppState;
use pg_storage::AutosaveStore;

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
