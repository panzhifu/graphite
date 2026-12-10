//! Application configuration storage.

mod config;
mod store;

pub use config::{AppConfig, Theme, WindowConfig, default_config_path, default_log_dir};
pub use store::{ConfigStore, Unsaved};
