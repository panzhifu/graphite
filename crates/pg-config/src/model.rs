//! Application configuration model. All fields are defaultable for forward compatibility.

use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub log: LogConfig,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub editor: EditorConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub shortcuts: ShortcutsConfig,
    #[serde(default)]
    pub recent_projects: Vec<RecentProjectRef>,
    #[serde(default)]
    pub workspace: WorkspacePreferences,
    #[serde(default)]
    pub plugins: PluginConfig,
}

/// Plugin enable flags mirrored from the plugin catalog's `plugins.json`.
/// The catalog on disk is the source of truth; this copy is only persisted
/// through the settings dialog so existing config files stay compatible.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    pub enabled: std::collections::BTreeMap<String, bool>,
}

/// A recently opened 剧目 (project), for the project switcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProjectRef {
    pub id: String,
    pub name: String,
    /// Directory containing project.json.
    pub path: String,
    pub last_opened: u64,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub canvases: usize,
}

fn default_version() -> u32 {
    CONFIG_VERSION
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            log: LogConfig::default(),
            appearance: AppearanceConfig::default(),
            editor: EditorConfig::default(),
            sync: SyncConfig::default(),
            update: UpdateConfig::default(),
            shortcuts: ShortcutsConfig::default(),
            recent_projects: Vec::new(),
            workspace: Default::default(),
            plugins: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogConfig {
    #[serde(default = "default_log_directory")]
    pub directory: String,
    #[serde(default = "default_log_file")]
    pub file_name: String,
    #[serde(default = "default_max_bytes")]
    pub max_bytes: u64,
    #[serde(default = "default_max_archives")]
    pub max_archives: usize,
    #[serde(default = "default_log_level")]
    pub level: String,
}

fn default_log_directory() -> String {
    "logs".into()
}
fn default_log_file() -> String {
    "graphite.log".into()
}
fn default_max_bytes() -> u64 {
    1024 * 1024
}
fn default_max_archives() -> usize {
    3
}
fn default_log_level() -> String {
    "Info".into()
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            directory: default_log_directory(),
            file_name: default_log_file(),
            max_bytes: default_max_bytes(),
            max_archives: default_max_archives(),
            level: default_log_level(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppearanceConfig {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_theme_variant")]
    pub theme_variant: String,
    #[serde(default = "default_font_size")]
    pub font_size: u32,
    #[serde(default = "default_locale")]
    pub locale: String,
}

fn default_theme() -> String {
    "system".into()
}
fn default_theme_variant() -> String {
    "Default".into()
}
fn default_font_size() -> u32 {
    14
}
fn default_locale() -> String {
    "zh-CN".into()
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            theme_variant: default_theme_variant(),
            font_size: default_font_size(),
            locale: default_locale(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorConfig {
    #[serde(default = "default_autosave")]
    pub autosave_interval_secs: u64,
    #[serde(default = "default_true")]
    pub autosave_enabled: bool,
    #[serde(default = "default_true")]
    pub grid_visible: bool,
    #[serde(default)]
    pub snap_to_grid: bool,
    /// Align dragged nodes to other nodes' edges and centers.
    #[serde(default = "default_true")]
    pub smart_snap: bool,
    /// Snapping distance in screen pixels.
    #[serde(default = "default_snap_threshold")]
    pub snap_threshold_px: u32,
    /// Collision behaviour while moving or resizing nodes: push, block, none.
    #[serde(default = "default_collision_strategy")]
    pub collision_strategy: String,
}

fn default_collision_strategy() -> String {
    "push".into()
}

fn default_autosave() -> u64 {
    30
}
fn default_true() -> bool {
    true
}

fn default_snap_threshold() -> u32 {
    6
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            autosave_interval_secs: default_autosave(),
            autosave_enabled: default_true(),
            grid_visible: default_true(),
            snap_to_grid: false,
            collision_strategy: default_collision_strategy(),
            smart_snap: default_true(),
            snap_threshold_px: default_snap_threshold(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default = "default_cache_dir")]
    pub cache_dir: String,
}

fn default_cache_dir() -> String {
    "cache".into()
}

/// Default update feed host. `latest-<target>.json` is published to every
/// GitHub Release by `.github/workflows/release.yml`, so this URL always
/// resolves to the newest release regardless of its tag.
const DEFAULT_UPDATE_BASE: &str = "https://github.com/panzhifu/graphite/releases/latest/download";

/// Default Ed25519 verifying key, matching the private key stored in the
/// `UPDATER_PRIVATE_KEY` repository secret.
const DEFAULT_UPDATE_PUBLIC_KEY: &str = "OHuPHnKrN+lvs79qCsKTmc5/oQN12PAEWZQKyJS6TJk=";

/// Build the release manifest URL for a target key such as `windows-x86_64`.
pub fn default_update_manifest_url(target: &str) -> String {
    format!("{DEFAULT_UPDATE_BASE}/latest-{target}.json")
}

/// Update feed and verification settings. All fields are defaultable so
/// existing config files keep working.
///
/// `public_key` is a base64 Ed25519 verifying key. When non-empty, a
/// downloaded update must carry a valid signature over `version + sha256`.
/// When empty, only the manifest's SHA-256 is enforced; set the key before
/// pointing `manifest_url` at an untrusted feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// HTTPS URL of the release manifest (`latest.json`). Empty disables checks.
    pub manifest_url: String,
    /// Check once at startup.
    pub auto_check: bool,
    /// Base64 Ed25519 public key used to verify downloaded assets.
    pub public_key: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        Self {
            manifest_url: default_update_manifest_url(&target),
            auto_check: false,
            public_key: DEFAULT_UPDATE_PUBLIC_KEY.to_string(),
        }
    }
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: String::new(),
            cache_dir: default_cache_dir(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutsConfig {
    #[serde(default = "default_keymap")]
    pub keymap_path: String,
    #[serde(default)]
    pub custom_bindings: Option<String>,
}

fn default_keymap() -> String {
    "keymap.json".into()
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            keymap_path: default_keymap(),
            custom_bindings: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePreferences {
    pub default_directory: std::path::PathBuf,
    pub restore_tabs: bool,
    pub show_home: bool,
    pub minimap: bool,
    pub recent_limit: usize,
    pub reverse_zoom: bool,
    pub sensitivity: u32,
}
impl Default for WorkspacePreferences {
    fn default() -> Self {
        Self {
            default_directory: Default::default(),
            restore_tabs: true,
            show_home: true,
            minimap: true,
            recent_limit: 20,
            reverse_zoom: false,
            sensitivity: 100,
        }
    }
}

impl AppConfig {
    pub fn remember(&mut self, mut entry: RecentProjectRef) {
        if let Some(old) = self.recent_projects.iter().find(|p| p.path == entry.path) {
            entry.favorite = old.favorite;
        }
        self.recent_projects.retain(|p| p.path != entry.path);
        self.recent_projects.insert(0, entry);
        let mut ordinary = 0;
        self.recent_projects.retain(|p| {
            if p.favorite {
                return true;
            }
            ordinary += 1;
            ordinary <= self.workspace.recent_limit.max(1)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_complete() {
        let config = AppConfig::default();
        assert_eq!(config.version, CONFIG_VERSION);
        assert_eq!(config.log.level, "Info");
        assert_eq!(config.appearance.font_size, 14);
        assert_eq!(config.appearance.theme_variant, "Default");
        assert!(config.editor.grid_visible);
        assert!(!config.sync.enabled);
        assert!(
            config.update.manifest_url.starts_with(
                "https://github.com/panzhifu/graphite/releases/latest/download/latest-"
            )
        );
        assert!(!config.update.public_key.is_empty());
    }

    #[test]
    fn update_manifest_url_uses_target_key() {
        assert_eq!(
            default_update_manifest_url("windows-x86_64"),
            "https://github.com/panzhifu/graphite/releases/latest/download/latest-windows-x86_64.json"
        );
        assert_eq!(
            default_update_manifest_url("linux-x86_64"),
            "https://github.com/panzhifu/graphite/releases/latest/download/latest-linux-x86_64.json"
        );
    }

    #[test]
    fn missing_fields_use_defaults() {
        let config: AppConfig =
            serde_json::from_str(r#"{"appearance":{"theme":"light"}}"#).unwrap();
        assert_eq!(config.appearance.theme, "light");
        assert_eq!(config.appearance.theme_variant, "Default");
        assert_eq!(config.appearance.font_size, 14);
        assert_eq!(config.editor.autosave_interval_secs, 30);
        assert!(config.editor.autosave_enabled);
        assert_eq!(config.editor.collision_strategy, "push");
        assert_eq!(config.version, CONFIG_VERSION);
    }

    #[test]
    fn json_round_trip() {
        let config = AppConfig::default();
        let json = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<AppConfig>(&json).unwrap(), config);
    }

    #[test]
    fn recent_list_keeps_favorites_and_updates_count_without_duplicates() {
        let mut config = AppConfig::default();
        config.workspace.recent_limit = 1;
        let entry = |name: &str, favorite: bool| RecentProjectRef {
            id: name.into(),
            name: name.into(),
            path: name.into(),
            last_opened: 1,
            canvases: 1,
            favorite,
        };
        config.remember(entry("star", true));
        config.remember(entry("other", false));
        config.remember(entry("new", false));
        assert_eq!(config.recent_projects.len(), 2);
        let mut updated = entry("star", false);
        updated.canvases = 8;
        config.remember(updated);
        assert_eq!(config.recent_projects.len(), 2);
        assert!(config.recent_projects[0].favorite);
        assert_eq!(config.recent_projects[0].canvases, 8);
    }
}
