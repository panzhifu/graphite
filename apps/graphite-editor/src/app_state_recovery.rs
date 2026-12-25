//! Crash-recovery snapshot storage integration for the shared application state.

use crate::app_state::AppState;
use pg_storage::AutosaveStore;

impl AppState {
    pub(crate) fn recovery_store(&self) -> Option<AutosaveStore> {
        let root = self.project_store.as_ref()?.folder_root()?;
        Some(AutosaveStore::new(root.join(".graphite/recovery")))
    }
}
