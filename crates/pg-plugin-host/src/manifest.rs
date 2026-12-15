//! Plugin manifest: the only boundary data accepted from plugin authors.
//!
//! A manifest is read from a plugin directory's `plugin.toml`. Missing fields
//! fall back to defaults, unknown fields are ignored, and invalid values (bad
//! ids, missing module file, non-WASM bytes) are rejected with a stable error
//! code before the plugin is ever instantiated.

use std::path::Path;

use pg_error::{AppError, ErrorCode};
use pg_model::KindId;
use serde::{Deserialize, Serialize};

use crate::HostResult;

pub const MANIFEST_FILE: &str = "plugin.toml";

/// Stable name of the manifest file inside a plugin directory.
pub fn manifest_file_name() -> &'static str {
    MANIFEST_FILE
}

/// Capabilities a plugin declares. Defaults to none; a capability listed here
/// grants nothing until the host enforces it, so the settings UI shows these
/// as declarations rather than guarantees.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginCapabilities {
    pub read_graph: bool,
    pub write_graph: bool,
    pub register_panel: bool,
    pub network: bool,
    pub shell: bool,
}

/// Typed manifest after boundary validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    /// Stable dotted ID, e.g. `plugin.outline`.
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// WASM module path, relative to the plugin directory.
    #[serde(default = "default_module")]
    pub module: String,
    /// Node kind UUIDs contributed by this plugin.
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub capabilities: PluginCapabilities,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

fn default_module() -> String {
    "plugin.wasm".to_string()
}

impl PluginManifest {
    /// Parse a manifest from TOML text, validating all boundary values.
    pub fn parse(text: &str) -> HostResult<Self> {
        let manifest: Self = toml::from_str(text).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid plugin manifest")
                .with_source(error)
                .with_field("file", MANIFEST_FILE)
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Read and parse a manifest from `directory/plugin.toml`.
    pub fn load(directory: &Path) -> HostResult<Self> {
        let path = directory.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin manifest")
                .with_source(error)
                .with_field("path", path.to_string_lossy())
        })?;
        Self::parse(&text)
    }

    /// Convert declared kind strings into typed IDs, rejecting malformed UUIDs.
    pub fn kind_ids(&self) -> HostResult<Vec<KindId>> {
        self.kinds
            .iter()
            .map(|value| {
                KindId::parse(value).map_err(|error| {
                    AppError::new(
                        ErrorCode::PluginLoadFailed,
                        "invalid node kind in plugin manifest",
                    )
                    .with_source(error)
                    .with_field("plugin", self.id.clone())
                    .with_field("kind", value.clone())
                })
            })
            .collect()
    }

    /// Absolute path of the WASM module relative to its plugin directory.
    pub fn module_path(&self, directory: &Path) -> HostResult<std::path::PathBuf> {
        let module = Path::new(&self.module);
        if module.is_absolute()
            || module
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin module path must be a relative path inside the plugin directory",
            )
            .with_field("plugin", self.id.clone())
            .with_field("module", self.module.clone()));
        }
        Ok(directory.join(module))
    }

    fn validate(&self) -> HostResult<()> {
        if self.id.trim().is_empty() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin id must not be empty",
            ));
        }
        if !self
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
        {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin id may only contain ASCII letters, digits, '.', '_' and '-'",
            )
            .with_field("plugin", self.id.clone()));
        }
        if self.module.trim().is_empty() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin module must not be empty",
            )
            .with_field("plugin", self.id.clone()));
        }
        // Validate declared kinds at the boundary too, not only at load time.
        self.kind_ids()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str) -> String {
        format!(
            "id = \"{id}\"\nname = \"Demo\"\nmodule = \"plugin.wasm\"\nkinds = [\"00000000-0000-0000-0000-000000000001\"]\n"
        )
    }

    #[test]
    fn parse_accepts_valid_manifest() {
        let parsed = PluginManifest::parse(&manifest("plugin.demo")).unwrap();
        assert_eq!(parsed.id, "plugin.demo");
        assert_eq!(parsed.version, "0.1.0");
        assert_eq!(parsed.kind_ids().unwrap().len(), 1);
        assert_eq!(parsed.capabilities, PluginCapabilities::default());
    }

    #[test]
    fn parse_rejects_bad_id_and_bad_kind() {
        assert!(PluginManifest::parse(&manifest("bad id")).is_err());
        let bad_kind = "id = \"p\"\nkinds = [\"not-a-uuid\"]\n";
        assert!(PluginManifest::parse(bad_kind).is_err());
    }

    #[test]
    fn module_path_rejects_traversal() {
        let parsed = PluginManifest::parse(&manifest("plugin.demo")).unwrap();
        assert!(parsed.module_path(Path::new("/tmp/plugins/demo")).is_ok());
        let traversal = "id = \"p\"\nmodule = \"../evil.wasm\"\n";
        let parsed = PluginManifest::parse(traversal).unwrap();
        assert!(parsed.module_path(Path::new("/tmp/plugins/demo")).is_err());
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let text = format!("{}future_field = 42\n", manifest("plugin.demo"));
        assert!(PluginManifest::parse(&text).is_ok());
    }
}
