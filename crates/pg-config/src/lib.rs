//! Local-first application configuration.

pub mod ai;
pub mod model;
pub mod store;

pub use ai::ai_requires_api_key;
pub use model::{
    AGENT_BACKEND_ACP, AGENT_BACKEND_BUILTIN, AGENT_BACKEND_CLAUDE_CODE, AGENT_BACKEND_CODEX,
    AI_API_ANTHROPIC_MESSAGES, AI_API_GOOGLE_GENERATIVE_AI, AI_API_OPENAI_COMPLETIONS,
    AI_API_OPENAI_RESPONSES, AI_PROVIDER_ANTHROPIC, AI_PROVIDER_DEEPSEEK, AI_PROVIDER_GOOGLE,
    AI_PROVIDER_MOONSHOT, AI_PROVIDER_OLLAMA, AI_PROVIDER_OPENAI, AI_PROVIDER_OPENAI_COMPATIBLE,
    AI_PROVIDER_OPENROUTER, AI_PROVIDER_QWEN, AI_PROVIDER_ZAI, AiConfig, AiEmployeeOverride,
    AiSelection, AppConfig, AppearanceConfig, CONFIG_VERSION, CompanyUiConfig,
    ContextModelOverride, ContextPolicyConfig, EditorConfig, LogConfig, PluginConfig,
    RecentProjectRef, ResolvedContextPolicy, ShortcutsConfig, SyncConfig, TTS_PROVIDER_CLOUD,
    TTS_PROVIDER_OFF, TTS_PROVIDER_SYSTEM, UpdateConfig, VOICE_PROVIDER_CLOUD,
    VOICE_PROVIDER_LOCAL, VoiceConfig,
};
pub use store::{ConfigStore, FileConfigStore, update};
