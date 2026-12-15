//! Local-first application configuration.

pub mod model;
pub mod store;

pub use model::{
    AppConfig, AppearanceConfig, CONFIG_VERSION, EditorConfig, LogConfig, PluginConfig,
    RecentProjectRef, ShortcutsConfig, SyncConfig,
};
pub use store::{ConfigStore, FileConfigStore, update};
