//! Plugin manifest: the only boundary data accepted from plugin authors.
//!
//! A manifest is read from a plugin directory's `plugin.toml`. Missing fields
//! fall back to defaults, unknown fields are ignored, and invalid values (bad
//! ids, missing module file, non-WASM bytes) are rejected with a stable error
//! code before the plugin is ever instantiated.

use std::path::Path;

use pg_error::{AppError, ErrorCode};
use pg_model::{KindId, PluginPanelDescriptor, PluginToolDescriptor};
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

fn default_tool_risk() -> String {
    "read".into()
}

fn default_tool_parameters() -> serde_json::Value {
    serde_json::json!({"type": "object"})
}

/// One Agent tool declared in the manifest and executed by the plugin module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginToolManifest {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_tool_risk")]
    pub risk: String,
    #[serde(default = "default_tool_parameters")]
    pub parameters: serde_json::Value,
    #[serde(default = "default_tool_exposure")]
    pub exposure: String,
    #[serde(default = "default_tool_category")]
    pub category: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub guidance: Option<String>,
    #[serde(default = "default_tool_concurrency")]
    pub concurrency: String,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn default_tool_exposure() -> String {
    "deferred".into()
}

fn default_tool_category() -> String {
    "plugin".into()
}

fn default_tool_concurrency() -> String {
    "sequential".into()
}

/// One host-rendered panel declared in the manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginPanelManifest {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
}

/// Typed manifest after boundary validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Standalone Agent tools executed through the module's `tool_call` export.
    #[serde(default)]
    pub tools: Vec<PluginToolManifest>,
    /// Host-rendered panels executed through the module's `panel` export.
    #[serde(default)]
    pub panels: Vec<PluginPanelManifest>,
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

    /// Convert declared tools into registry descriptors with stable IDs.
    pub fn tool_descriptors(&self) -> HostResult<Vec<PluginToolDescriptor>> {
        self.tools
            .iter()
            .map(|tool| {
                let label = if tool.label.trim().is_empty() {
                    tool.name.clone()
                } else {
                    tool.label.clone()
                };
                let description = if tool.description.trim().is_empty() {
                    label.clone()
                } else {
                    tool.description.clone()
                };
                let id = if self.id.starts_with("plugin.") {
                    format!("{}.{}", self.id, tool.name)
                } else {
                    format!("plugin.{}.{}", self.id, tool.name)
                };
                Ok(PluginToolDescriptor {
                    plugin_id: self.id.clone(),
                    id,
                    label,
                    description,
                    parameters: tool.parameters.clone(),
                    risk: tool.risk.clone(),
                    exposure: tool.exposure.clone(),
                    category: tool.category.clone(),
                    keywords: tool.keywords.clone(),
                    guidance: tool.guidance.clone(),
                    concurrency: tool.concurrency.clone(),
                    timeout_ms: tool.timeout_ms,
                })
            })
            .collect()
    }

    /// Convert declared panels into registry descriptors with stable IDs.
    pub fn panel_descriptors(&self) -> HostResult<Vec<PluginPanelDescriptor>> {
        if !self.panels.is_empty() && !self.capabilities.register_panel {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin declares panels without capabilities.register_panel = true",
            )
            .with_field("plugin", self.id.clone()));
        }
        self.panels
            .iter()
            .map(|panel| {
                let id = format!("{}.panel.{}", self.id, panel.id);
                let title = if panel.title.trim().is_empty() {
                    panel.id.clone()
                } else {
                    panel.title.clone()
                };
                Ok(PluginPanelDescriptor {
                    plugin_id: self.id.clone(),
                    id,
                    title,
                    description: panel.description.clone(),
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
        let mut names = std::collections::BTreeSet::new();
        for tool in &self.tools {
            let name = tool.name.as_str();
            let valid_name = !name.is_empty()
                && name.len() <= 64
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'-')
                })
                && !name.starts_with('-');
            if !valid_name {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "plugin tool name may only contain lowercase ASCII letters, digits, '_' and '-'",
                )
                .with_field("plugin", self.id.clone())
                .with_field("tool", name.to_string()));
            }
            if !names.insert(name) {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "duplicate plugin tool name",
                )
                .with_field("plugin", self.id.clone())
                .with_field("tool", name.to_string()));
            }
            if !matches!(tool.risk.as_str(), "read" | "write" | "network" | "shell") {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "plugin tool risk must be read, write, network or shell",
                )
                .with_field("plugin", self.id.clone())
                .with_field("tool", name.to_string()));
            }
            if !tool.parameters.is_object() {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "plugin tool parameters must be a JSON object",
                )
                .with_field("plugin", self.id.clone())
                .with_field("tool", name.to_string()));
            }
            if !matches!(tool.exposure.as_str(), "direct" | "deferred") {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "plugin tool exposure must be direct or deferred",
                )
                .with_field("plugin", self.id.clone())
                .with_field("tool", name.to_string()));
            }
            if !matches!(tool.concurrency.as_str(), "sequential" | "parallel_safe") {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "plugin tool concurrency must be sequential or parallel_safe",
                )
                .with_field("plugin", self.id.clone())
                .with_field("tool", name.to_string()));
            }
        }
        if !self.panels.is_empty() && !self.capabilities.register_panel {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin declares panels without capabilities.register_panel = true",
            )
            .with_field("plugin", self.id.clone()));
        }
        let mut panel_ids = std::collections::BTreeSet::new();
        for panel in &self.panels {
            let id = panel.id.as_str();
            let valid = !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'-')
                })
                && !id.starts_with('-');
            if !valid {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "plugin panel id may only contain lowercase ASCII letters, digits, '_' and '-'",
                )
                .with_field("plugin", self.id.clone())
                .with_field("panel", id.to_string()));
            }
            if !panel_ids.insert(id) {
                return Err(AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "duplicate plugin panel id",
                )
                .with_field("plugin", self.id.clone())
                .with_field("panel", id.to_string()));
            }
        }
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
    fn panels_require_register_panel_capability_and_unique_ids() {
        let missing_cap = format!(
            "{}[[panels]]\nid = \"main\"\ntitle = \"Main\"\n",
            manifest("plugin.demo")
        );
        assert!(PluginManifest::parse(&missing_cap).is_err());
        let duplicate = format!(
            "{}[capabilities]\nregister_panel = true\n[[panels]]\nid = \"main\"\n[[panels]]\nid = \"main\"\n",
            manifest("plugin.demo")
        );
        assert!(PluginManifest::parse(&duplicate).is_err());
        let valid = format!(
            "{}[capabilities]\nregister_panel = true\n[[panels]]\nid = \"main\"\ntitle = \"Main\"\n",
            manifest("plugin.demo")
        );
        let parsed = PluginManifest::parse(&valid).unwrap();
        let panels = parsed.panel_descriptors().unwrap();
        assert_eq!(panels.len(), 1);
        assert_eq!(panels[0].id, "plugin.demo.panel.main");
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
    fn parses_declared_agent_tools() {
        let text = format!(
            "{}[capabilities]\nnetwork = true\n[[tools]]\nname = \"search\"\nlabel = \"Web search\"\ndescription = \"Search the web\"\nrisk = \"network\"\nparameters = {{ type = \"object\", properties = {{ query = {{ type = \"string\" }} }}, required = [\"query\"] }}\n",
            manifest("plugin.web-search")
        );
        let parsed = PluginManifest::parse(&text).unwrap();
        assert!(parsed.capabilities.network);
        let tools = parsed.tool_descriptors().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].id, "plugin.web-search.search");
        assert_eq!(tools[0].risk, "network");
        assert_eq!(tools[0].parameters["required"][0], "query");
    }

    #[test]
    fn rejects_bad_tool_declarations() {
        for block in [
            "[[tools]]\nname = \"Bad Name\"\nrisk = \"read\"\n",
            "[[tools]]\nname = \"search\"\nrisk = \"admin\"\n",
            "[[tools]]\nname = \"search\"\nparameters = [1, 2]\n",
            "[[tools]]\nname = \"search\"\n[[tools]]\nname = \"search\"\n",
        ] {
            let text = format!("{}{}", manifest("plugin.demo"), block);
            assert!(PluginManifest::parse(&text).is_err(), "{block}");
        }
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let text = format!("{}future_field = 42\n", manifest("plugin.demo"));
        assert!(PluginManifest::parse(&text).is_ok());
    }
}
