//! Plugin directory catalog and registry construction.
//!
//! The catalog owns plugin files and enable flags on disk. It never holds a
//! GPUI type or a live plugin instance: each reload builds a fresh
//! `PluginRegistry` from validated manifests and WASM module bytes.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use pg_error::{AppError, ErrorCode};
use pg_model::PluginRegistry;
use pg_wasm::WasmPlugin;
use serde::{Deserialize, Serialize};

use crate::HostResult;

use crate::manifest::{MANIFEST_FILE, PluginManifest};

const STATE_FILE: &str = "plugins.json";
const STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct PluginState {
    schema_version: u32,
    enabled: BTreeMap<String, bool>,
}

impl Default for PluginState {
    fn default() -> Self {
        Self {
            schema_version: STATE_VERSION,
            enabled: BTreeMap::new(),
        }
    }
}

/// Runtime status of an installed plugin after a catalog scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginStatus {
    /// Manifest and module loaded successfully.
    Loaded,
    /// Present on disk but disabled by the user.
    Disabled,
    /// Present but invalid; contains a user-facing reason.
    Failed(String),
}

impl PluginStatus {
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Loaded)
    }
}

/// Pure-data view of an installed plugin for the settings UI.
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledPlugin {
    pub manifest: PluginManifest,
    pub directory: PathBuf,
    pub enabled: bool,
    pub status: PluginStatus,
    /// Stable IDs of standalone Agent tools declared in the manifest.
    pub tools: Vec<String>,
}

/// Manages the plugin directory: scan, install, remove and enable flags.
#[derive(Debug, Clone)]
pub struct PluginCatalog {
    root: PathBuf,
}

impl PluginCatalog {
    /// Create a catalog rooted at `root`. The directory is created on first
    /// write, not here, so constructing a catalog is side-effect free.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Default plugin directory: `<config_dir>/plugins`, overridable by
    /// `GRAPHITE_PLUGINS_DIR` for tests and portable installs.
    pub fn default_directory() -> PathBuf {
        if let Some(path) = std::env::var_os("GRAPHITE_PLUGINS_DIR") {
            return PathBuf::from(path);
        }
        pg_config_dir().join("plugins")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn state_path(&self) -> PathBuf {
        self.root.join(STATE_FILE)
    }

    fn load_state(&self) -> HostResult<PluginState> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(PluginState::default());
        }
        let text = fs::read_to_string(&path).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin state")
                .with_source(error)
                .with_field("path", path.to_string_lossy())
        })?;
        let state: PluginState = serde_json::from_str(&text).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid plugin state")
                .with_source(error)
                .with_field("path", path.to_string_lossy())
        })?;
        if state.schema_version > STATE_VERSION {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin state version is newer than this build",
            )
            .with_field("path", path.to_string_lossy()));
        }
        Ok(state)
    }

    fn save_state(&self, state: &PluginState) -> HostResult<()> {
        fs::create_dir_all(&self.root).map_err(|error| {
            AppError::new(
                ErrorCode::PluginLoadFailed,
                "cannot create plugin directory",
            )
            .with_source(error)
            .with_field("path", self.root.to_string_lossy())
        })?;
        let path = self.state_path();
        let text = serde_json::to_string_pretty(state).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot encode plugin state")
                .with_source(error)
        })?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot write plugin state")
                .with_source(error)
                .with_field("path", tmp.to_string_lossy())
        })?;
        fs::rename(&tmp, &path).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot commit plugin state")
                .with_source(error)
                .with_field("path", path.to_string_lossy())
        })
    }

    /// Scan the plugin directory and return a display-safe snapshot.
    pub fn list(&self) -> HostResult<Vec<InstalledPlugin>> {
        let state = self.load_state()?;
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut plugins = Vec::new();
        let entries = fs::read_dir(&self.root).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot list plugin directory")
                .with_source(error)
                .with_field("path", self.root.to_string_lossy())
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin entry")
                    .with_source(error)
            })?;
            let directory = entry.path();
            if !directory.is_dir() || !directory.join(MANIFEST_FILE).exists() {
                continue;
            }
            let hydrated = match self.hydrate(&directory, &state) {
                Ok(plugin) => plugin,
                Err(error) => {
                    log::warn!(target: "pg_wasm", "invalid plugin: {error}");
                    let name = directory.file_name().map_or_else(
                        || "plugin".into(),
                        |name| name.to_string_lossy().into_owned(),
                    );
                    let slug = sanitize_slug(&name);
                    let id = if slug.is_empty() {
                        "plugin.invalid".to_string()
                    } else {
                        format!("plugin.{slug}")
                    };
                    let enabled = state.enabled.get(&id).copied().unwrap_or(true);
                    InstalledPlugin {
                        manifest: PluginManifest {
                            id,
                            name,
                            version: "0.1.0".into(),
                            description: String::new(),
                            module: "plugin.wasm".into(),
                            kinds: Vec::new(),
                            capabilities: Default::default(),
                            tools: Vec::new(),
                            panels: Vec::new(),
                        },
                        directory: directory.clone(),
                        enabled,
                        status: PluginStatus::Failed(error.to_string()),
                        tools: Vec::new(),
                    }
                }
            };
            plugins.push(hydrated);
        }
        plugins.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        Ok(plugins)
    }

    fn hydrate(&self, directory: &Path, state: &PluginState) -> HostResult<InstalledPlugin> {
        let manifest = PluginManifest::load(directory)?;
        let descriptors = manifest.tool_descriptors()?;
        let tools = descriptors.iter().map(|tool| tool.id.clone()).collect();
        let enabled = state.enabled.get(&manifest.id).copied().unwrap_or(true);
        let status = if !enabled {
            PluginStatus::Disabled
        } else {
            match load_wasm(directory, &manifest, descriptors) {
                Ok(_) => PluginStatus::Loaded,
                Err(error) => PluginStatus::Failed(error.to_string()),
            }
        };
        Ok(InstalledPlugin {
            manifest,
            directory: directory.to_path_buf(),
            enabled,
            status,
            tools,
        })
    }

    /// Set a plugin's enabled flag and persist it immediately.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> HostResult<()> {
        let mut state = self.load_state()?;
        state.enabled.insert(id.to_string(), enabled);
        self.save_state(&state)
    }

    /// Install a `.wasm` file into a new plugin directory with a minimal
    /// manifest. `name` is used as the directory slug; the plugin ID is stable
    /// and derived from it.
    pub fn install(&self, wasm_path: &Path, name: &str) -> HostResult<PluginManifest> {
        let slug = sanitize_slug(name);
        if slug.is_empty() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin name must contain at least one letter or digit",
            ));
        }
        let bytes = fs::read(wasm_path).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin file")
                .with_source(error)
                .with_field("path", wasm_path.to_string_lossy())
        })?;
        WasmPlugin::from_wasm(&slug, &bytes, Vec::new())?;
        let directory = self.root.join(&slug);
        if directory.exists() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "a plugin with this name is already installed",
            )
            .with_field("plugin", slug.clone()));
        }
        fs::create_dir_all(&directory).map_err(|error| {
            AppError::new(
                ErrorCode::PluginLoadFailed,
                "cannot create plugin directory",
            )
            .with_source(error)
            .with_field("path", directory.to_string_lossy())
        })?;
        let module_path = directory.join("plugin.wasm");
        fs::write(&module_path, bytes).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot write plugin module")
                .with_source(error)
                .with_field("path", module_path.to_string_lossy())
        })?;
        let manifest = PluginManifest {
            id: format!("plugin.{slug}"),
            name: name.to_string(),
            version: "0.1.0".to_string(),
            description: String::new(),
            module: "plugin.wasm".to_string(),
            kinds: Vec::new(),
            capabilities: Default::default(),
            tools: Vec::new(),
            panels: Vec::new(),
        };
        let manifest_text = toml::to_string_pretty(&manifest).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot encode plugin manifest")
                .with_source(error)
        })?;
        fs::write(directory.join(MANIFEST_FILE), manifest_text).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot write plugin manifest")
                .with_source(error)
                .with_field("path", directory.join(MANIFEST_FILE).to_string_lossy())
        })?;
        Ok(manifest)
    }

    /// Install or update a plugin from a source directory containing
    /// `plugin.toml` and its declared module. The whole plugin is validated
    /// (manifest, module path, WASM compilation) before anything is copied;
    /// only the manifest and module file are written into
    /// `<root>/<slug>/`. An existing plugin with the same id is replaced.
    pub fn install_dir(&self, source: &Path) -> HostResult<PluginManifest> {
        if !source.is_dir() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin source is not a directory",
            )
            .with_field("path", source.to_string_lossy()));
        }
        let manifest = PluginManifest::load(source)?;
        let descriptors = manifest.tool_descriptors()?;
        let module = manifest.module_path(source)?;
        let source_canon = source.canonicalize().map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot resolve plugin source")
                .with_source(error)
                .with_field("path", source.to_string_lossy())
        })?;
        let module_canon = module.canonicalize().map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "cannot resolve plugin module")
                .with_source(error)
                .with_field("path", module.to_string_lossy())
        })?;
        if !module_canon.starts_with(&source_canon) || !module_canon.is_file() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin module must be a regular file inside the plugin directory",
            )
            .with_field("plugin", manifest.id.clone()));
        }
        load_wasm(source, &manifest, descriptors)?;
        let base = manifest.id.strip_prefix("plugin.").unwrap_or(&manifest.id);
        let slug = sanitize_slug(base);
        if slug.is_empty() {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin id must contain at least one letter or digit",
            )
            .with_field("plugin", manifest.id.clone()));
        }
        if let Ok(target_canon) = self.root.join(&slug).canonicalize()
            && target_canon == source_canon
        {
            return Ok(manifest);
        }
        let directory = self.root.join(&slug);
        if directory.exists()
            && let Ok(existing) = PluginManifest::load(&directory)
            && existing.id != manifest.id
        {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "another plugin already uses this directory slug",
            )
            .with_field("plugin", manifest.id.clone())
            .with_field("directory", slug));
        }
        fs::create_dir_all(&self.root).map_err(|error| {
            AppError::new(
                ErrorCode::PluginLoadFailed,
                "cannot create plugin directory",
            )
            .with_source(error)
            .with_field("path", self.root.to_string_lossy())
        })?;
        static NEXT_INSTALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let staging = self.root.join(format!(
            ".{slug}.installing-{}-{}",
            std::process::id(),
            NEXT_INSTALL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&staging);
        let copy_result = (|| -> HostResult<()> {
            fs::create_dir_all(&staging).map_err(|error| {
                AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "cannot create plugin staging directory",
                )
                .with_source(error)
                .with_field("path", staging.to_string_lossy())
            })?;
            let manifest_text =
                fs::read_to_string(source.join(MANIFEST_FILE)).map_err(|error| {
                    AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin manifest")
                        .with_source(error)
                        .with_field("path", source.join(MANIFEST_FILE).to_string_lossy())
                })?;
            fs::write(staging.join(MANIFEST_FILE), manifest_text).map_err(|error| {
                AppError::new(ErrorCode::PluginLoadFailed, "cannot write plugin manifest")
                    .with_source(error)
            })?;
            let module_rel = manifest.module_path(Path::new(""))?;
            let target_module = staging.join(&module_rel);
            if let Some(parent) = target_module.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    AppError::new(
                        ErrorCode::PluginLoadFailed,
                        "cannot create plugin module directory",
                    )
                    .with_source(error)
                })?;
            }
            let bytes = fs::read(&module_canon).map_err(|error| {
                AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin module")
                    .with_source(error)
            })?;
            fs::write(&target_module, bytes).map_err(|error| {
                AppError::new(ErrorCode::PluginLoadFailed, "cannot write plugin module")
                    .with_source(error)
            })?;
            Ok(())
        })();
        if let Err(error) = copy_result {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        if directory.exists() {
            fs::remove_dir_all(&directory).map_err(|error| {
                let _ = fs::remove_dir_all(&staging);
                AppError::new(
                    ErrorCode::PluginLoadFailed,
                    "cannot replace installed plugin",
                )
                .with_source(error)
                .with_field("path", directory.to_string_lossy())
            })?;
        }
        if let Err(error) = fs::rename(&staging, &directory) {
            let _ = fs::remove_dir_all(&staging);
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "cannot commit installed plugin",
            )
            .with_source(error)
            .with_field("path", directory.to_string_lossy()));
        }
        Ok(manifest)
    }

    /// Remove an installed plugin directory and its enable flag.
    pub fn remove(&self, id: &str) -> HostResult<()> {
        let plugins = self.list()?;
        let plugin = plugins
            .into_iter()
            .find(|plugin| plugin.manifest.id == id)
            .ok_or_else(|| {
                AppError::new(ErrorCode::PluginLoadFailed, "plugin is not installed")
                    .with_field("plugin", id.to_string())
            })?;
        fs::remove_dir_all(&plugin.directory).map_err(|error| {
            AppError::new(
                ErrorCode::PluginLoadFailed,
                "cannot remove plugin directory",
            )
            .with_source(error)
            .with_field("path", plugin.directory.to_string_lossy())
        })?;
        let mut state = self.load_state()?;
        state.enabled.remove(id);
        self.save_state(&state)
    }

    /// Build a fresh registry from `base` plus every enabled, valid plugin.
    /// The base registry carries built-in plugins and is rebuilt by the caller
    /// on each reload.
    pub fn build_registry(&self, base: PluginRegistry) -> HostResult<PluginRegistry> {
        let mut registry = base;
        let existing: Vec<String> = registry
            .plugin_ids()
            .into_iter()
            .map(str::to_string)
            .collect();
        for plugin in self.list()? {
            if !plugin.status.is_enabled() || existing.contains(&plugin.manifest.id) {
                continue;
            }
            let Ok(descriptors) = plugin.manifest.tool_descriptors() else {
                continue;
            };
            match load_wasm(&plugin.directory, &plugin.manifest, descriptors) {
                Ok(wasm) => registry.register(Box::new(wasm)),
                Err(error) => {
                    log::warn!(target: "pg_wasm", "skipping plugin {}: {error}", plugin.manifest.id);
                }
            }
        }
        Ok(registry)
    }
}

fn load_wasm(
    directory: &Path,
    manifest: &PluginManifest,
    tools: Vec<pg_model::PluginToolDescriptor>,
) -> HostResult<WasmPlugin> {
    let path = manifest.module_path(directory)?;
    let bytes = fs::read(&path).map_err(|error| {
        AppError::new(ErrorCode::PluginLoadFailed, "cannot read plugin module")
            .with_source(error)
            .with_field("path", path.to_string_lossy())
    })?;
    let kinds = manifest.kind_ids()?;
    let panels = manifest.panel_descriptors()?;
    WasmPlugin::from_wasm_with_tools_and_panels(
        manifest.id.clone(),
        &bytes,
        kinds,
        tools,
        panels,
        manifest.capabilities.network,
    )
}

fn sanitize_slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    slug.trim_matches('-').to_ascii_lowercase()
}

fn pg_config_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("GRAPHITE_CONFIG_DIR") {
        return PathBuf::from(path);
    }
    #[cfg(windows)]
    {
        if let Some(path) = std::env::var_os("APPDATA") {
            return PathBuf::from(path).join("graphite");
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("graphite");
        }
    }
    PathBuf::from(".graphite")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("graphite-plugin-host-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    // Minimal valid WASM module: (module) with no imports or exports.
    const EMPTY_WASM: &[u8] = b"\0asm\x01\0\0\0";

    #[test]
    fn install_dir_validates_and_replaces_plugin() {
        let root = temp_root();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/web-search");
        let catalog = PluginCatalog::new(root.join("plugins"));
        let manifest = catalog.install_dir(&source).unwrap();
        assert_eq!(manifest.id, "plugin.web-search");
        let installed = root.join("plugins/web-search");
        assert!(installed.join("plugin.toml").is_file());
        assert!(installed.join("plugin.wat").is_file());
        assert_eq!(catalog.list().unwrap().len(), 1);
        // Reinstall replaces the same plugin in place rather than duplicating it.
        catalog.install_dir(&source).unwrap();
        assert_eq!(catalog.list().unwrap().len(), 1);
        // Invalid module bytes fail before anything is copied.
        let bad = root.join("bad-source");
        fs::create_dir_all(&bad).unwrap();
        fs::write(
            bad.join("plugin.toml"),
            "id = \"plugin.bad\"\nmodule = \"plugin.wat\"\n",
        )
        .unwrap();
        fs::write(bad.join("plugin.wat"), "not wasm").unwrap();
        assert!(catalog.install_dir(&bad).is_err());
        assert!(!root.join("plugins/bad").exists());
        // Module path traversal is rejected at the manifest boundary.
        let traversal = root.join("traversal");
        fs::create_dir_all(&traversal).unwrap();
        fs::write(
            traversal.join("plugin.toml"),
            "id = \"plugin.traversal\"\nmodule = \"../evil.wasm\"\n",
        )
        .unwrap();
        assert!(catalog.install_dir(&traversal).is_err());
    }

    #[test]
    fn hello_template_panel_roundtrip() {
        let root = temp_root();
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/template/hello-tool");
        let catalog = PluginCatalog::new(root.join("plugins"));
        let manifest = catalog.install_dir(&source).unwrap();
        assert_eq!(manifest.panels.len(), 1);
        let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
        let panel = registry.plugin_panels()[0].clone();
        assert_eq!(panel.id, "plugin.hello-tool.panel.hello");
        let request = pg_model::PanelRequest {
            panel: panel.id.clone(),
            action: None,
            payload: None,
        };
        let descriptor = registry.call_panel(&panel.id, &request).unwrap().unwrap();
        assert_eq!(descriptor.title.as_deref(), Some("Hello 插件"));
        assert!(
            descriptor
                .blocks
                .iter()
                .any(|block| matches!(block, pg_model::PanelBlock::Button { .. }))
        );
        let refreshed = registry
            .call_panel(
                &panel.id,
                &pg_model::PanelRequest {
                    panel: panel.id.clone(),
                    action: Some("refresh".into()),
                    payload: None,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(descriptor, refreshed);
    }

    #[test]
    fn list_is_empty_for_fresh_directory() {
        let root = temp_root();
        let catalog = PluginCatalog::new(root.join("plugins"));
        assert!(catalog.list().unwrap().is_empty());
    }

    #[test]
    fn install_list_enable_remove_roundtrip() {
        let root = temp_root();
        let wasm = root.join("demo.wasm");
        fs::write(&wasm, EMPTY_WASM).unwrap();
        let catalog = PluginCatalog::new(root.join("plugins"));
        let manifest = catalog.install(&wasm, "Demo").unwrap();
        assert_eq!(manifest.id, "plugin.demo");

        let plugins = catalog.list().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].status, PluginStatus::Loaded);
        assert!(plugins[0].enabled);

        catalog.set_enabled("plugin.demo", false).unwrap();
        let plugins = catalog.list().unwrap();
        assert!(!plugins[0].enabled);
        assert_eq!(plugins[0].status, PluginStatus::Disabled);

        catalog.set_enabled("plugin.demo", true).unwrap();
        catalog.remove("plugin.demo").unwrap();
        assert!(catalog.list().unwrap().is_empty());
    }

    #[test]
    fn install_rejects_non_wasm_file() {
        let root = temp_root();
        let bad = root.join("bad.wasm");
        fs::write(&bad, b"not wasm").unwrap();
        let catalog = PluginCatalog::new(root.join("plugins"));
        assert!(catalog.install(&bad, "Bad").is_err());
    }

    #[test]
    fn invalid_plugins_are_isolated_and_visible_as_failed() {
        let root = temp_root();
        let good_wasm = root.join("good.wasm");
        fs::write(&good_wasm, EMPTY_WASM).unwrap();
        let plugins = root.join("plugins");
        let catalog = PluginCatalog::new(&plugins);
        catalog.install(&good_wasm, "Good").unwrap();

        let broken = plugins.join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(
            broken.join(MANIFEST_FILE),
            "id = \"plugin.broken\"\nmodule = \"plugin.wasm\"\n",
        )
        .unwrap();
        fs::write(broken.join("plugin.wasm"), b"not wasm").unwrap();

        let invalid = plugins.join("invalid");
        fs::create_dir_all(&invalid).unwrap();
        fs::write(invalid.join(MANIFEST_FILE), "id = \"bad id\"\n").unwrap();

        let listed = catalog.list().unwrap();
        assert!(
            listed
                .iter()
                .any(|plugin| plugin.manifest.id == "plugin.good"
                    && plugin.status == PluginStatus::Loaded)
        );
        assert!(
            listed
                .iter()
                .any(|plugin| plugin.manifest.id == "plugin.broken"
                    && matches!(plugin.status, PluginStatus::Failed(_)))
        );
        assert!(
            listed
                .iter()
                .any(|plugin| plugin.manifest.id == "plugin.invalid"
                    && matches!(plugin.status, PluginStatus::Failed(_)))
        );

        let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn build_registry_uses_base_and_enabled_plugins() {
        let root = temp_root();
        let wasm = root.join("demo.wasm");
        fs::write(&wasm, EMPTY_WASM).unwrap();
        let catalog = PluginCatalog::new(root.join("plugins"));
        catalog.install(&wasm, "Demo").unwrap();
        let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
        assert_eq!(registry.len(), 1);

        catalog.set_enabled("plugin.demo", false).unwrap();
        let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
        assert_eq!(registry.len(), 0);
    }
}
