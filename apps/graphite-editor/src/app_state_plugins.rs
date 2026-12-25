//! Plugin catalog administration: install / enable / remove / reload.
//!
//! The rebuilt registry is installed on `AppState::engine` so validation and
//! rendering always see the same plugin set.

use std::sync::Arc;

use crate::app_state::AppState;

impl AppState {
    /// Rebuild the plugin registry from disk so enabled/disabled and installed
    /// plugins take effect immediately. The canvas observes `AppState` and
    /// redraws with the new registry on the next frame.
    pub(crate) fn reload_plugins(&mut self) {
        #[cfg(feature = "agent")]
        self.tools.plugins(Vec::new());
        match self.plugin_catalog.list() {
            Ok(plugins) => self.installed_plugins = plugins,
            Err(error) => {
                self.plugin_error = Some(crate::ui_error::UiError::from(error));
                return;
            }
        }
        let base = crate::seed::seed_with_font(self.font.clone()).1;
        match self.plugin_catalog.build_registry(base) {
            Ok(registry) => {
                #[cfg(feature = "agent")]
                self.tools.plugins(registry.agent_tools());
                self.engine.replace_plugins(Arc::new(registry));
                self.plugin_error = None;
            }
            Err(error) => self.plugin_error = Some(crate::ui_error::UiError::from(error)),
        }
    }

    pub(crate) fn install_plugin(&mut self, path: &std::path::Path, name: &str) {
        let result = self.plugin_catalog.install(path, name);
        if let Err(error) = result {
            self.plugin_error = Some(crate::ui_error::UiError::from(error));
            return;
        }
        self.reload_plugins();
    }

    pub(crate) fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        if let Err(error) = self.plugin_catalog.set_enabled(id, enabled) {
            self.plugin_error = Some(crate::ui_error::UiError::from(error));
            return;
        }
        self.reload_plugins();
    }

    pub(crate) fn remove_plugin(&mut self, id: &str) {
        if let Err(error) = self.plugin_catalog.remove(id) {
            self.plugin_error = Some(crate::ui_error::UiError::from(error));
            return;
        }
        self.reload_plugins();
    }
}
