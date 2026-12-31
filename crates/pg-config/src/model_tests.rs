//! Tests for application configuration model.

use super::*;
use crate::ai_requires_api_key;

#[test]
fn default_is_complete() {
    let config = AppConfig::default();
    assert_eq!(config.version, CONFIG_VERSION);
    assert_eq!(config.log.level, "Info");
    assert_eq!(config.appearance.font_size, 14);
    assert_eq!(config.appearance.theme_variant, "Default");
    assert_eq!(config.ai.provider, "deepseek");
    assert_eq!(config.ai.api, "openai-completions");
    assert_eq!(config.ai.model, "deepseek-v4-flash");
    assert_eq!(config.ai.permission_mode, "ask");
    assert_eq!(config.ai.context_max_events, 200);
    assert_eq!(config.ai.context_max_chars, 100_000);
    assert_eq!(config.ai.context_keep_recent, 30);
    assert!(config.ai.reasoning_effort.is_empty());
    assert_eq!(config.ai.reasoning_effort_value(), None);
    assert_eq!(config.ai.agent_backend, AGENT_BACKEND_BUILTIN);
    assert!(config.ai.agent_command.is_empty());
    assert!(config.ai.agent_args.is_empty());
    assert!(config.ai.agent_workdir.is_empty());
    assert_eq!(config.voice.provider, "local");
    assert_eq!(config.voice.language, "zh");
    assert_eq!(config.voice.tts_provider, TTS_PROVIDER_SYSTEM);
    assert!(config.voice.tts_voice.is_empty());
    assert_eq!(config.voice.tts_model, "tts-1");
    assert!(config.voice.tts_base_url.is_empty());
    assert!(config.editor.grid_visible);
    assert!(!config.sync.enabled);
    assert!(
        config
            .update
            .manifest_url
            .starts_with("https://github.com/panzhifu/graphite/releases/latest/download/latest-")
    );
    assert!(!config.update.public_key.is_empty());
}

#[test]
fn ai_config_no_longer_serializes_legacy_tool_mode() {
    let value = serde_json::to_value(AppConfig::default()).unwrap();
    assert!(value["ai"].get("tool_mode").is_none());
}

#[test]
fn local_ai_endpoints_do_not_require_api_key() {
    assert!(!ai_requires_api_key(
        "openai-compatible",
        "http://127.0.0.1:3425/v1"
    ));
    assert!(!ai_requires_api_key(
        "openai-compatible",
        "http://localhost:11434/v1"
    ));
    assert!(!ai_requires_api_key(
        "openai-compatible",
        "http://[::1]:8080/v1"
    ));
    assert!(!ai_requires_api_key("ollama", "https://example.com/v1"));
    assert!(ai_requires_api_key(
        "openai-compatible",
        "https://api.openai.com/v1"
    ));
    assert!(ai_requires_api_key("deepseek", "https://api.deepseek.com"));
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
    assert_eq!(openai.api, AI_API_OPENAI_COMPLETIONS);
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
        context_max_events: 128,
        ..AiConfig::default()
    };
    let switched = AiConfig {
        permission_mode: custom.permission_mode.clone(),
        context_max_events: custom.context_max_events,
        ..AiConfig::default_for_provider(AI_PROVIDER_OLLAMA)
    };
    assert_eq!(switched.permission_mode, "yolo");
    assert_eq!(switched.context_max_events, 128);
}

#[test]
fn employee_overrides_resolve_role_then_employee() {
    let mut config = AppConfig::default().ai;
    config.model = "global/model".into();
    config.reasoning_effort = "low".into();
    config.employee_overrides = vec![
        AiEmployeeOverride {
            role_id: "engineering".into(),
            reasoning_effort: Some("high".into()),
            ..AiEmployeeOverride::default()
        },
        AiEmployeeOverride {
            role_id: "qa".into(),
            model: Some("role/model".into()),
            ..AiEmployeeOverride::default()
        },
        AiEmployeeOverride {
            employee_id: "GH-0000".into(),
            model: Some("boss/model".into()),
            reasoning_effort: Some("max".into()),
            ..AiEmployeeOverride::default()
        },
    ];
    let global = config.resolve_selection("GH-0001", &[]);
    assert_eq!(global.model, "global/model");
    assert_eq!(global.reasoning_effort.as_deref(), Some("low"));

    let role = config.resolve_selection("GH-0001", &["engineering".into()]);
    assert_eq!(role.model, "global/model");
    assert_eq!(role.reasoning_effort.as_deref(), Some("high"));

    let employee = config.resolve_selection("GH-0000", &["engineering".into(), "qa".into()]);
    assert_eq!(employee.model, "boss/model");
    assert_eq!(employee.reasoning_effort.as_deref(), Some("max"));

    let other_role = config.resolve_selection("GH-0002", &["qa".into()]);
    assert_eq!(other_role.model, "role/model");
    assert_eq!(other_role.reasoning_effort.as_deref(), Some("low"));
}

#[test]
fn employee_override_selects_agent_backend() {
    let mut config = AppConfig::default().ai;
    assert_eq!(config.agent_backend, AGENT_BACKEND_BUILTIN);
    config.employee_overrides = vec![
        AiEmployeeOverride {
            role_id: "engineering".into(),
            agent_backend: Some(" Codex ".into()),
            ..AiEmployeeOverride::default()
        },
        AiEmployeeOverride {
            employee_id: "GH-0007".into(),
            agent_backend: Some("claude-code".into()),
            ..AiEmployeeOverride::default()
        },
    ];
    assert_eq!(
        config
            .resolve_selection("GH-0001", &["engineering".into()])
            .agent_backend,
        "codex"
    );
    assert_eq!(
        config
            .resolve_selection("GH-0007", &["engineering".into()])
            .agent_backend,
        "claude-code"
    );
    assert_eq!(
        config.resolve_selection("GH-0001", &[]).agent_backend,
        AGENT_BACKEND_BUILTIN
    );
}

#[test]
fn agent_backend_fields_round_trip_and_default() {
    let mut config = AppConfig::default();
    config.ai.agent_backend = AGENT_BACKEND_ACP.into();
    config.ai.agent_command = "opencode".into();
    config.ai.agent_args = vec!["acp".into()];
    config.ai.agent_workdir = "/work/project".into();
    let json = serde_json::to_string(&config).unwrap();
    let decoded: AppConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, config);

    let legacy: AppConfig = serde_json::from_str(r#"{"version":1}"#).unwrap();
    assert_eq!(legacy.ai.agent_backend, AGENT_BACKEND_BUILTIN);
    assert!(legacy.ai.agent_command.is_empty());
    assert!(legacy.ai.agent_args.is_empty());
    assert!(legacy.ai.agent_workdir.is_empty());
}

#[test]
fn employee_override_can_clear_global_effort() {
    let mut config = AppConfig::default().ai;
    config.reasoning_effort = "high".into();
    config.employee_overrides = vec![AiEmployeeOverride {
        employee_id: "GH-0001".into(),
        reasoning_effort: Some(String::new()),
        ..AiEmployeeOverride::default()
    }];
    let selection = config.resolve_selection("GH-0001", &[]);
    assert_eq!(selection.reasoning_effort, None);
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
    assert_eq!(config.ai.api, "openai-completions");
    assert_eq!(config.ai.base_url, "https://api.deepseek.com");
    assert_eq!(config.ai.context_max_events, 200);
    assert_eq!(config.ai.context_max_chars, 100_000);
    assert_eq!(config.ai.context_keep_recent, 30);
    assert!(config.ai.reasoning_effort.is_empty());
    assert_eq!(config.ai.agent_backend, AGENT_BACKEND_BUILTIN);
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

#[test]
fn context_policy_merges_exact_model_override_over_defaults() {
    let policy = ContextPolicyConfig {
        soft_limit_tokens: 128_000,
        keep_recent_tokens: 20_000,
        model_overrides: vec![ContextModelOverride {
            provider: "openai-compatible".into(),
            model: "qwenwork/deepseek-flash".into(),
            auto: None,
            soft_limit_tokens: Some(64_000),
            threshold_percent: Some(70),
            headroom_tokens: None,
            reserve_tokens: Some(24_000),
            keep_recent_tokens: Some(12_000),
        }],
        ..ContextPolicyConfig::default()
    };
    let resolved = policy.for_model("openai-compatible", "qwenwork/deepseek-flash");
    assert!(resolved.auto);
    assert_eq!(resolved.soft_limit_tokens, 64_000);
    assert_eq!(resolved.threshold_percent, 70);
    assert_eq!(resolved.headroom_tokens, 8_192);
    assert_eq!(resolved.reserve_tokens, 24_000);
    assert_eq!(resolved.keep_recent_tokens, 12_000);
    let other = policy.for_model("openai-compatible", "other");
    assert_eq!(other.soft_limit_tokens, 128_000);
    assert_eq!(other.keep_recent_tokens, 20_000);
}

#[test]
fn company_ui_task_board_preferences_default_and_round_trip() {
    let config = AppConfig::default();
    assert_eq!(config.company_ui.task_view, None);
    assert_eq!(config.company_ui.task_embedded_view, None);
    assert_eq!(config.company_ui.task_lane_order, None);
    assert_eq!(config.company_ui.task_hidden_lanes, None);

    let mut legacy = serde_json::to_value(AppConfig::default()).unwrap();
    legacy["company_ui"] = serde_json::json!({"chat_width": 420, "side_width": 460});
    let decoded: AppConfig = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.company_ui.chat_width, Some(420));
    assert_eq!(decoded.company_ui.side_width, Some(460));
    assert_eq!(decoded.company_ui.task_view, None);
    assert_eq!(decoded.company_ui.task_embedded_view, None);
    assert_eq!(decoded.company_ui.task_lane_order, None);
    assert_eq!(decoded.company_ui.task_hidden_lanes, None);

    let mut updated = AppConfig::default();
    updated.company_ui.task_view = Some("list".into());
    updated.company_ui.task_embedded_view = Some("board".into());
    updated.company_ui.task_lane_order = Some(vec!["review".into(), "todo".into()]);
    updated.company_ui.task_hidden_lanes = Some(vec!["cancelled".into()]);
    let json = serde_json::to_string(&updated).unwrap();
    let restored: AppConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(restored.company_ui, updated.company_ui);
}
