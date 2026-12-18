//! Local-first application configuration.

pub mod model;
pub mod store;

pub use model::{
    AI_PROVIDER_DEEPSEEK, AI_PROVIDER_OLLAMA, AI_PROVIDER_OPENAI_COMPATIBLE, AiConfig, AppConfig,
    AppearanceConfig, CONFIG_VERSION, EditorConfig, LogConfig, PluginConfig, RecentProjectRef,
    ShortcutsConfig, SyncConfig, UpdateConfig,
};
pub use store::{ConfigStore, FileConfigStore, update};
