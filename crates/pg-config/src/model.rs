//! Application configuration model.

use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 1;

/// Supported AI providers.
pub const AI_PROVIDER_DEEPSEEK: &str = "deepseek";
pub const AI_PROVIDER_OPENAI_COMPATIBLE: &str = "openai-compatible";
pub const AI_PROVIDER_OLLAMA: &str = "ollama";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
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
    #[serde(default)]
    pub ai: AiConfig,
}

/// Non-secret AI provider settings. API keys are stored in the system
/// credential manager, never in `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiConfig {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    /// Stable id: `ask`, `trust`, `readonly`, `deny`, `yolo`.
    pub permission_mode: String,
    pub max_steps: usize,
    #[serde(default = "default_context_max_events")]
    pub context_max_events: usize,
    #[serde(default = "default_context_max_chars")]
    pub context_max_chars: usize,
    #[serde(default = "default_context_keep_recent")]
    pub context_keep_recent: usize,
}

fn default_context_max_events() -> usize {
    64
}

fn default_context_max_chars() -> usize {
    24_000
}

fn default_context_keep_recent() -> usize {
    12
}

impl Default for AiConfig {
    fn default() -> Self {
        Self::default_for_provider(AI_PROVIDER_DEEPSEEK)
    }
}

impl AiConfig {
    /// Sensible defaults when switching to `provider`. Permission and step
    /// settings are preserved; only provider-specific fields are replaced.
    pub fn default_for_provider(provider: &str) -> Self {
        let current = Self::default_values();
        let (model, base_url) = match provider {
            AI_PROVIDER_OPENAI_COMPATIBLE => ("gpt-4o-mini", "https://api.openai.com/v1"),
            AI_PROVIDER_OLLAMA => ("llama3.1", "http://localhost:11434/v1"),
            _ => (current.model.as_str(), current.base_url.as_str()),
        };
        Self {
            provider: provider.to_owned(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            permission_mode: current.permission_mode,
            max_steps: current.max_steps,
            context_max_events: current.context_max_events,
            context_max_chars: current.context_max_chars,
            context_keep_recent: current.context_keep_recent,
        }
    }

    fn default_values() -> Self {
        Self {
            provider: AI_PROVIDER_DEEPSEEK.into(),
            model: "deepseek-v4-flash".into(),
            base_url: "https://api.deepseek.com".into(),
            permission_mode: "ask".into(),
            max_steps: 8,
            context_max_events: default_context_max_events(),
            context_max_chars: default_context_max_chars(),
            context_keep_recent: default_context_keep_recent(),
        }
    }
}

/// Plugin enable flags mirrored from the plugin catalog's `plugins.json`.
/// The catalog on disk is the source of truth; this copy is only persisted
/// through the settings dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginConfig {
    pub enabled: std::collections::BTreeMap<String, bool>,
}

/// A recently opened 剧目 (project), for the project switcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
            ai: AiConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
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
#[serde(default, deny_unknown_fields)]
pub struct UpdateConfig {
    /// HTTPS URL of the release manifest (`latest.json`). Empty disables checks.
    pub manifest_url: String,
    /// Check once at startup.
    pub auto_check: bool,
    /// Download an available update in the background after checking.
    #[serde(default)]
    pub auto_download: bool,
    /// Install a verified update silently after downloading.
    #[serde(default)]
    pub auto_install: bool,
    /// Base64 Ed25519 public key used to verify downloaded assets.
    pub public_key: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        Self {
            manifest_url: default_update_manifest_url(&target),
            auto_check: false,
            auto_download: false,
            auto_install: false,
            public_key: DEFAULT_UPDATE_PUBLIC_KEY.to_string(),
        }
    }
}

impl UpdateConfig {
    /// Enforce the update policy invariants at the configuration boundary.
    /// Installing requires downloading, and downloading requires checking.
    pub fn normalize(&mut self) {
        if self.auto_install {
            self.auto_download = true;
        }
        if self.auto_download {
            self.auto_check = true;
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
#[serde(deny_unknown_fields)]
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
#[serde(default, deny_unknown_fields)]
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
        assert_eq!(config.ai.provider, "deepseek");
        assert_eq!(config.ai.model, "deepseek-v4-flash");
        assert_eq!(config.ai.permission_mode, "ask");
        assert_eq!(config.ai.max_steps, 8);
        assert_eq!(config.ai.context_max_events, 64);
        assert_eq!(config.ai.context_max_chars, 24_000);
        assert_eq!(config.ai.context_keep_recent, 12);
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
    fn provider_defaults_are_reasonable() {
        let openai = AiConfig::default_for_provider(AI_PROVIDER_OPENAI_COMPATIBLE);
        assert_eq!(openai.provider, AI_PROVIDER_OPENAI_COMPATIBLE);
        assert_eq!(openai.base_url, "https://api.openai.com/v1");
        assert_eq!(openai.model, "gpt-4o-mini");

        let ollama = AiConfig::default_for_provider(AI_PROVIDER_OLLAMA);
        assert_eq!(ollama.provider, AI_PROVIDER_OLLAMA);
        assert_eq!(ollama.base_url, "http://localhost:11434/v1");
        assert_eq!(ollama.model, "llama3.1");

        let deepseek = AiConfig::default_for_provider(AI_PROVIDER_DEEPSEEK);
        assert_eq!(deepseek, AiConfig::default());

        let custom = AiConfig {
            permission_mode: "yolo".into(),
            max_steps: 32,
            ..AiConfig::default()
        };
        let switched = AiConfig {
            permission_mode: custom.permission_mode.clone(),
            max_steps: custom.max_steps,
            ..AiConfig::default_for_provider(AI_PROVIDER_OLLAMA)
        };
        assert_eq!(switched.permission_mode, "yolo");
        assert_eq!(switched.max_steps, 32);
    }

    #[test]
    fn optional_fields_use_defaults_with_explicit_version() {
        let config: AppConfig =
            serde_json::from_str(r#"{"version":1,"appearance":{"theme":"light"}}"#).unwrap();
        assert_eq!(config.appearance.theme, "light");
        assert_eq!(config.appearance.theme_variant, "Default");
        assert_eq!(config.appearance.font_size, 14);
        assert_eq!(config.editor.autosave_interval_secs, 30);
        assert!(config.editor.autosave_enabled);
        assert_eq!(config.editor.collision_strategy, "push");
        assert_eq!(config.ai.base_url, "https://api.deepseek.com");
        assert_eq!(config.ai.context_max_events, 64);
        assert_eq!(config.ai.context_max_chars, 24_000);
        assert_eq!(config.ai.context_keep_recent, 12);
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
