//! Host-side plugin discovery, manifest validation and lifecycle.
//!
//! This crate is pure logic: it never touches GPUI and never owns document
//! data. It validates plugin manifests at the file boundary, converts them
//! into typed values, and builds a [`pg_model::PluginRegistry`] from installed
//! WASM plugins. All public APIs return `AppResult<T>` or explicit `Option<T>`.

mod catalog;
mod manifest;

pub use catalog::{InstalledPlugin, PluginCatalog, PluginStatus};
pub use manifest::{PluginCapabilities, PluginManifest, PluginToolManifest, manifest_file_name};

/// Result alias used by all host APIs.
pub type HostResult<T> = Result<T, pg_error::AppError>;
