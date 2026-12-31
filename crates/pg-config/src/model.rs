//! Application configuration model.

use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 1;

/// Supported voice-input backends.
pub const VOICE_PROVIDER_LOCAL: &str = "local";
pub const VOICE_PROVIDER_CLOUD: &str = "cloud";

/// Supported text-to-speech backends.
pub const TTS_PROVIDER_SYSTEM: &str = "system";
pub const TTS_PROVIDER_CLOUD: &str = "cloud";
pub const TTS_PROVIDER_OFF: &str = "off";

/// Supported AI providers.
pub const AI_PROVIDER_DEEPSEEK: &str = "deepseek";
pub const AI_PROVIDER_OPENAI: &str = "openai";
pub const AI_PROVIDER_OPENAI_COMPATIBLE: &str = "openai-compatible";
pub const AI_PROVIDER_ANTHROPIC: &str = "anthropic";
pub const AI_PROVIDER_GOOGLE: &str = "google";
pub const AI_PROVIDER_MOONSHOT: &str = "moonshotai";
pub const AI_PROVIDER_ZAI: &str = "zai";
pub const AI_PROVIDER_QWEN: &str = "qwen";
pub const AI_PROVIDER_OPENROUTER: &str = "openrouter";
pub const AI_PROVIDER_OLLAMA: &str = "ollama";

/// Supported wire protocols.
pub const AI_API_OPENAI_COMPLETIONS: &str = "openai-completions";
pub const AI_API_OPENAI_RESPONSES: &str = "openai-responses";
pub const AI_API_ANTHROPIC_MESSAGES: &str = "anthropic-messages";
pub const AI_API_GOOGLE_GENERATIVE_AI: &str = "google-generative-ai";

/// Agent backend kinds for company employees.
pub const AGENT_BACKEND_BUILTIN: &str = "builtin";
pub const AGENT_BACKEND_CLAUDE_CODE: &str = "claude-code";
pub const AGENT_BACKEND_CODEX: &str = "codex";
pub const AGENT_BACKEND_ACP: &str = "acp";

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
    #[serde(default)]
    pub voice: VoiceConfig,
    /// Company workbench layout preferences (persisted card widths).
    #[serde(default)]
    pub company_ui: CompanyUiConfig,
    /// Adaptive context compression budget policy.
    #[serde(default)]
    pub context: ContextPolicyConfig,
}

/// Persisted layout preferences for the company workbench employee view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CompanyUiConfig {
    /// Left employee-chat panel width in logical pixels.
    pub chat_width: Option<u32>,
    /// Right side panel / profile drawer width in logical pixels.
    pub side_width: Option<u32>,
    /// Task page layout: `board` or `list`.
    pub task_view: Option<String>,
    /// Embedded left-column task tab layout: `board` or `list`.
    pub task_embedded_view: Option<String>,
    /// Task board lane order by lane key (`todo`, `in_progress`, `review`, `completed`, `blocked`, `cancelled`).
    pub task_lane_order: Option<Vec<String>>,
    /// Task board lane keys hidden by the operator.
    pub task_hidden_lanes: Option<Vec<String>>,
}

/// Adaptive context compression configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextPolicyConfig {
    pub auto: bool,
    /// Soft cap for the effective window; `0` disables the cap.
    pub soft_limit_tokens: usize,
    pub threshold_percent: u32,
    pub headroom_tokens: usize,
    pub reserve_tokens: usize,
    pub keep_recent_tokens: usize,
    #[serde(default)]
    pub model_overrides: Vec<ContextModelOverride>,
}

impl Default for ContextPolicyConfig {
    fn default() -> Self {
        Self {
            auto: true,
            soft_limit_tokens: 128_000,
            threshold_percent: 80,
            headroom_tokens: 8_192,
            reserve_tokens: 16_384,
            keep_recent_tokens: 20_000,
            model_overrides: Vec::new(),
        }
    }
}

/// Exact provider/model overrides for context policy fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextModelOverride {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub auto: Option<bool>,
    #[serde(default)]
    pub soft_limit_tokens: Option<usize>,
    #[serde(default)]
    pub threshold_percent: Option<u32>,
    #[serde(default)]
    pub headroom_tokens: Option<usize>,
    #[serde(default)]
    pub reserve_tokens: Option<usize>,
    #[serde(default)]
    pub keep_recent_tokens: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedContextPolicy {
    pub auto: bool,
    pub soft_limit_tokens: usize,
    pub threshold_percent: u32,
    pub headroom_tokens: usize,
    pub reserve_tokens: usize,
    pub keep_recent_tokens: usize,
}

impl ContextPolicyConfig {
    /// Resolve exact provider/model override over global defaults.
    pub fn for_model(&self, provider: &str, model: &str) -> ResolvedContextPolicy {
        let provider = provider.trim();
        let model = model.trim();
        let override_entry = self
            .model_overrides
            .iter()
            .find(|entry| entry.provider.trim() == provider && entry.model.trim() == model);
        ResolvedContextPolicy {
            auto: override_entry
                .and_then(|entry| entry.auto)
                .unwrap_or(self.auto),
            soft_limit_tokens: override_entry
                .and_then(|entry| entry.soft_limit_tokens)
                .unwrap_or(self.soft_limit_tokens),
            threshold_percent: override_entry
                .and_then(|entry| entry.threshold_percent)
                .unwrap_or(self.threshold_percent),
            headroom_tokens: override_entry
                .and_then(|entry| entry.headroom_tokens)
                .unwrap_or(self.headroom_tokens),
            reserve_tokens: override_entry
                .and_then(|entry| entry.reserve_tokens)
                .unwrap_or(self.reserve_tokens),
            keep_recent_tokens: override_entry
                .and_then(|entry| entry.keep_recent_tokens)
                .unwrap_or(self.keep_recent_tokens),
        }
    }
}

/// General voice-input configuration shared by all apps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceConfig {
    /// `local` (system sherpa-onnx) or `cloud` (OpenAI-compatible transcription).
    pub provider: String,
    /// Recognition language hint, e.g. `zh`, `en`, `zh-en`.
    pub language: String,
    /// Optional explicit local model directory. Empty auto-detects the active
    /// local model installed by the system voice-input package.
    pub local_model_dir: String,
    /// Cloud transcription endpoint root, e.g. `https://api.openai.com/v1`.
    pub cloud_base_url: String,
    /// Cloud transcription model id.
    pub cloud_model: String,
    /// Text-to-speech backend: `system`, `cloud` or `off`.
    pub tts_provider: String,
    /// System voice name or cloud voice id; empty uses the backend default.
    pub tts_voice: String,
    /// Cloud TTS model id.
    pub tts_model: String,
    /// Cloud TTS endpoint root; empty reuses `cloud_base_url`.
    pub tts_base_url: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            provider: "local".into(),
            language: "zh".into(),
            local_model_dir: String::new(),
            cloud_base_url: "https://api.openai.com/v1".into(),
            cloud_model: "whisper-1".into(),
            tts_provider: TTS_PROVIDER_SYSTEM.into(),
            tts_voice: String::new(),
            tts_model: "tts-1".into(),
            tts_base_url: String::new(),
        }
    }
}

/// Non-secret AI provider settings. API keys are stored in the system
/// credential manager, never in `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiConfig {
    pub provider: String,
    #[serde(default = "default_ai_api")]
    pub api: String,
    pub model: String,
    pub base_url: String,
    /// Stable id: `ask`, `trust`, `readonly`, `deny`, `yolo`.
    pub permission_mode: String,
    #[serde(default = "default_context_max_events")]
    pub context_max_events: usize,
    #[serde(default = "default_context_max_chars")]
    pub context_max_chars: usize,
    #[serde(default = "default_context_keep_recent")]
    pub context_keep_recent: usize,
    /// Reasoning effort passed through to the provider (empty = model default).
    pub reasoning_effort: String,
    /// Per-employee or per-role model and reasoning-effort overrides.
    #[serde(default)]
    pub employee_overrides: Vec<AiEmployeeOverride>,
    /// Employee agent backend: `builtin` or an external agent (`claude-code` / `codex` / `acp`).
    #[serde(default = "default_agent_backend")]
    pub agent_backend: String,
    /// External agent executable; empty uses the backend default (`claude` / `codex`).
    #[serde(default)]
    pub agent_command: String,
    /// Extra command-line arguments passed to the external agent.
    #[serde(default)]
    pub agent_args: Vec<String>,
    /// Working directory for external agents; empty uses the first active project or config root.
    #[serde(default)]
    pub agent_workdir: String,
}

/// Model and reasoning-effort override matched by employee id or role id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiEmployeeOverride {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub employee_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_backend: Option<String>,
}

/// Effective model, reasoning effort and agent backend for one employee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSelection {
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub agent_backend: String,
}

fn default_ai_api() -> String {
    AI_API_OPENAI_COMPLETIONS.into()
}

fn default_agent_backend() -> String {
    AGENT_BACKEND_BUILTIN.into()
}

fn default_context_max_events() -> usize {
    200
}

fn default_context_max_chars() -> usize {
    100_000
}

fn default_context_keep_recent() -> usize {
    30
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
        let mut config = Self::default_values();
        let (api, model, base_url) = match provider {
            AI_PROVIDER_OPENAI => (
                AI_API_OPENAI_COMPLETIONS,
                "gpt-4o-mini",
                "https://api.openai.com/v1",
            ),
            AI_PROVIDER_OPENAI_COMPATIBLE => (
                AI_API_OPENAI_COMPLETIONS,
                "gpt-4o-mini",
                "https://api.openai.com/v1",
            ),
            AI_PROVIDER_ANTHROPIC => (
                AI_API_ANTHROPIC_MESSAGES,
                "claude-sonnet-4-5",
                "https://api.anthropic.com",
            ),
            AI_PROVIDER_GOOGLE => (
                AI_API_GOOGLE_GENERATIVE_AI,
                "gemini-2.5-flash",
                "https://generativelanguage.googleapis.com/v1beta",
            ),
            AI_PROVIDER_MOONSHOT => (
                AI_API_OPENAI_COMPLETIONS,
                "moonshot-v1-8k",
                "https://api.moonshot.cn/v1",
            ),
            AI_PROVIDER_ZAI => (
                AI_API_OPENAI_COMPLETIONS,
                "glm-4-flash",
                "https://open.bigmodel.cn/api/paas/v4",
            ),
            AI_PROVIDER_QWEN => (
                AI_API_OPENAI_COMPLETIONS,
                "qwen-plus",
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
            ),
            AI_PROVIDER_OPENROUTER => (
                AI_API_OPENAI_COMPLETIONS,
                "openai/gpt-4o-mini",
                "https://openrouter.ai/api/v1",
            ),
            AI_PROVIDER_OLLAMA => (
                AI_API_OPENAI_COMPLETIONS,
                "llama3.1",
                "http://localhost:11434/v1",
            ),
            _ => (
                AI_API_OPENAI_COMPLETIONS,
                "deepseek-v4-flash",
                "https://api.deepseek.com",
            ),
        };
        config.provider = provider.to_owned();
        config.api = api.to_owned();
        config.model = model.to_owned();
        config.base_url = base_url.to_owned();
        config
    }

    fn default_values() -> Self {
        Self {
            provider: AI_PROVIDER_DEEPSEEK.into(),
            api: AI_API_OPENAI_COMPLETIONS.into(),
            model: "deepseek-v4-flash".into(),
            base_url: "https://api.deepseek.com".into(),
            permission_mode: "ask".into(),
            context_max_events: default_context_max_events(),
            context_max_chars: default_context_max_chars(),
            context_keep_recent: default_context_keep_recent(),
            reasoning_effort: String::new(),
            employee_overrides: Vec::new(),
            agent_backend: AGENT_BACKEND_BUILTIN.into(),
            agent_command: String::new(),
            agent_args: Vec::new(),
            agent_workdir: String::new(),
        }
    }

    /// Configured reasoning effort, or `None` to follow the model default.
    pub fn reasoning_effort_value(&self) -> Option<&str> {
        let value = self.reasoning_effort.trim();
        (!value.is_empty()).then_some(value)
    }

    /// Resolve the effective model and reasoning effort for an employee.
    ///
    /// Role overrides apply in listed order first; employee overrides apply
    /// last, so the most specific match wins.
    pub fn resolve_selection(&self, employee_id: &str, role_ids: &[String]) -> AiSelection {
        let mut selection = AiSelection {
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort_value().map(str::to_owned),
            agent_backend: if self.agent_backend.trim().is_empty() {
                AGENT_BACKEND_BUILTIN.into()
            } else {
                self.agent_backend.trim().to_ascii_lowercase()
            },
        };
        for entry in &self.employee_overrides {
            let role = entry.role_id.trim();
            if !role.is_empty() && role_ids.iter().any(|assigned| assigned.trim() == role) {
                apply_override(entry, &mut selection);
            }
        }
        for entry in &self.employee_overrides {
            let employee = entry.employee_id.trim();
            if !employee.is_empty() && employee == employee_id.trim() {
                apply_override(entry, &mut selection);
            }
        }
        selection
    }
}

fn apply_override(entry: &AiEmployeeOverride, selection: &mut AiSelection) {
    if let Some(model) = entry
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        selection.model = model.to_owned();
    }
    if let Some(effort) = &entry.reasoning_effort {
        let effort = effort.trim();
        selection.reasoning_effort = (!effort.is_empty()).then(|| effort.to_owned());
    }
    if let Some(backend) = entry
        .agent_backend
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        selection.agent_backend = backend.to_ascii_lowercase();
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
            voice: VoiceConfig::default(),
            company_ui: CompanyUiConfig::default(),
            context: ContextPolicyConfig::default(),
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
#[path = "model_tests.rs"]
mod tests;
