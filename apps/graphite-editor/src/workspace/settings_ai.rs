//! AI provider settings page.
//!
//! Non-secret settings live in `config.json`. API keys are stored only in the
//! system credential manager so the settings file never contains a secret.

use super::{Workspace, settings::dropdown_item};
use crate::{i18n::ui, ui_error::UiError, workspace::agent::ai_credential_key};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, SharedString, Styled, WeakEntity,
    Window,
    component::{
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        setting::{SettingGroup, SettingItem, SettingPage},
    },
    div,
};
use pg_config::{
    AI_API_ANTHROPIC_MESSAGES, AI_API_GOOGLE_GENERATIVE_AI, AI_API_OPENAI_COMPLETIONS,
    AI_API_OPENAI_RESPONSES, AI_PROVIDER_ANTHROPIC, AI_PROVIDER_DEEPSEEK, AI_PROVIDER_GOOGLE,
    AI_PROVIDER_MOONSHOT, AI_PROVIDER_OLLAMA, AI_PROVIDER_OPENAI, AI_PROVIDER_OPENAI_COMPATIBLE,
    AI_PROVIDER_OPENROUTER, AI_PROVIDER_QWEN, AI_PROVIDER_ZAI, AiConfig,
};
use pg_error::ErrorCode;
use std::sync::{Arc, Mutex};

fn reasoning_effort_label(level: &str) -> String {
    match level {
        "off" => "off · 关闭思考".into(),
        "minimal" => "minimal · 极低".into(),
        "low" => "low · 低".into(),
        "medium" => "medium · 中".into(),
        "high" => "high · 高".into(),
        "xhigh" => "xhigh · 超高".into(),
        "max" => "max · 最高".into(),
        other => other.to_owned(),
    }
}

fn reasoning_effort_options(ai: &pg_config::AiConfig) -> Vec<(SharedString, SharedString)> {
    let config = pg_agent_core::ModelProviderConfig {
        provider: ai.provider.clone(),
        api: ai.api.clone(),
        api_key: None,
        base_url: ai.base_url.clone(),
        model: ai.model.clone(),
        reasoning_effort: None,
    };
    let info = pg_agent_core::cached_model_context_info(&config);
    let levels = pg_agent_core::reasoning_effort_choices(info.as_ref());
    let mut options = vec![(
        SharedString::from(""),
        SharedString::from("默认（跟随模型）"),
    )];
    for level in levels {
        let label = reasoning_effort_label(&level);
        options.push((SharedString::from(level), SharedString::from(label)));
    }
    options
}

impl Workspace {
    pub(crate) fn ai_inputs(
        config: &pg_config::AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Entity<InputState>, Entity<InputState>) {
        let model = cx.new(|cx| InputState::new(window, cx));
        model.update(cx, |input, cx| {
            input.set_value(config.ai.model.clone(), window, cx)
        });
        let base_url = cx.new(|cx| InputState::new(window, cx));
        base_url.update(cx, |input, cx| {
            input.set_value(config.ai.base_url.clone(), window, cx)
        });
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        (model, base_url, api_key)
    }

    pub(crate) fn ai_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = ui();
        let providers = vec![
            (AI_PROVIDER_DEEPSEEK.into(), ui.ai_provider_deepseek.into()),
            (AI_PROVIDER_OPENAI.into(), "OpenAI".into()),
            (AI_PROVIDER_ANTHROPIC.into(), "Anthropic".into()),
            (AI_PROVIDER_GOOGLE.into(), "Google Gemini".into()),
            (AI_PROVIDER_MOONSHOT.into(), "Kimi / Moonshot".into()),
            (AI_PROVIDER_ZAI.into(), "GLM / Zhipu".into()),
            (AI_PROVIDER_QWEN.into(), "通义千问".into()),
            (AI_PROVIDER_OPENROUTER.into(), "OpenRouter".into()),
            (
                AI_PROVIDER_OPENAI_COMPATIBLE.into(),
                ui.ai_provider_openai_compatible.into(),
            ),
            (AI_PROVIDER_OLLAMA.into(), ui.ai_provider_ollama.into()),
        ];
        let provider = dropdown_item(
            ui.ai_provider,
            weak,
            |w| w.config.ai.provider.clone().into(),
            |w, value: SharedString| {
                w.config.ai = AiConfig::default_for_provider(&value);
            },
            providers,
        );

        let model_field = self.ai_model.clone();
        let base_url_field = self.ai_base_url.clone();
        let save_weak = weak.clone();
        let last_synced = Arc::new(Mutex::new((
            self.config.ai.model.clone(),
            self.config.ai.base_url.clone(),
        )));
        let endpoint = SettingItem::render(move |_, window, cx| {
            let model = model_field.clone();
            let base_url = base_url_field.clone();
            let values = save_weak.read_with(cx, |w, _| {
                (w.config.ai.model.clone(), w.config.ai.base_url.clone())
            });
            if let Ok((cfg_model, cfg_base)) = values {
                let mut last = last_synced.lock().unwrap();
                if (cfg_model.clone(), cfg_base.clone()) != *last {
                    model.update(cx, |input, cx| {
                        input.set_value(cfg_model.clone(), window, cx)
                    });
                    base_url.update(cx, |input, cx| {
                        input.set_value(cfg_base.clone(), window, cx)
                    });
                    *last = (cfg_model, cfg_base);
                }
            }
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child(ui.ai_model))
                .child(Input::new(&model))
                .child(div().text_sm().child(ui.ai_base_url))
                .child(Input::new(&base_url))
                .child(
                    Button::new("ai-save-settings")
                        .primary()
                        .label(ui.ai_save_settings)
                        .on_click({
                            let w = save_weak.clone();
                            move |_, _, cx| {
                                let _ = w.update(cx, |w, cx| w.save_ai_settings(cx));
                            }
                        }),
                )
                .into_any_element()
        })
        .keywords([ui.ai_model, ui.ai_base_url, ui.ai_save_settings]);

        let api = dropdown_item(
            "API 协议",
            weak,
            |w| w.config.ai.api.clone().into(),
            |w, value: SharedString| w.config.ai.api = value.to_string(),
            vec![
                (
                    AI_API_OPENAI_COMPLETIONS.into(),
                    "OpenAI Chat Completions".into(),
                ),
                (AI_API_OPENAI_RESPONSES.into(), "OpenAI Responses".into()),
                (
                    AI_API_ANTHROPIC_MESSAGES.into(),
                    "Anthropic Messages".into(),
                ),
                (
                    AI_API_GOOGLE_GENERATIVE_AI.into(),
                    "Google Gemini API".into(),
                ),
            ],
        );

        let permission = dropdown_item(
            ui.ai_permission,
            weak,
            |w| w.config.ai.permission_mode.clone().into(),
            |w, value: SharedString| w.config.ai.permission_mode = value.to_string(),
            vec![
                ("ask".into(), ui.ai_permission_ask.into()),
                ("trust".into(), ui.ai_permission_trust.into()),
                ("readonly".into(), ui.ai_permission_readonly.into()),
                ("deny".into(), ui.ai_permission_deny.into()),
                ("yolo".into(), ui.ai_permission_yolo.into()),
            ],
        );

        let reasoning_effort = dropdown_item(
            ui.ai_reasoning_effort,
            weak,
            |w| w.config.ai.reasoning_effort.clone().into(),
            |w, value: SharedString| w.config.ai.reasoning_effort = value.to_string(),
            reasoning_effort_options(&self.config.ai),
        );

        let key_field = self.ai_api_key.clone();
        let save_key_weak = weak.clone();
        let delete_key_weak = weak.clone();
        let needs_key =
            pg_config::ai_requires_api_key(&self.config.ai.provider, &self.config.ai.base_url);
        let hint = if needs_key {
            ui.ai_key_hint
        } else {
            "当前为本机服务或 Ollama，不需要 API Key。"
        };
        let api_key = SettingItem::render(move |_, _, _| {
            let key = key_field.clone();
            let save = save_key_weak.clone();
            let delete = delete_key_weak.clone();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().child(hint))
                .child(Input::new(&key))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("ai-save-key")
                                .primary()
                                .label(ui.ai_save_key)
                                .on_click(move |_, _, cx| {
                                    let _ = save.update(cx, |w, cx| w.save_ai_key(cx));
                                }),
                        )
                        .child(
                            Button::new("ai-delete-key")
                                .label(ui.ai_delete_key)
                                .on_click(move |_, _, cx| {
                                    let _ = delete.update(cx, |w, cx| w.delete_ai_key(cx));
                                }),
                        ),
                )
                .into_any_element()
        })
        .keywords([ui.ai_api_key, ui.ai_save_key, ui.ai_delete_key]);

        SettingPage::new(ui.settings_ai).groups([
            SettingGroup::new()
                .title(ui.ai_provider)
                .items([provider, api]),
            SettingGroup::new().title(ui.ai_model).item(endpoint),
            SettingGroup::new().items([permission, reasoning_effort]),
            SettingGroup::new().title(ui.ai_api_key).item(api_key),
        ])
    }

    fn save_ai_settings(&mut self, cx: &mut Context<Self>) {
        let model = self.ai_model.read(cx).value().trim().to_string();
        let base_url = self.ai_base_url.read(cx).value().trim().to_string();
        if model.is_empty() || base_url.is_empty() {
            self.error = Some(UiError::local(ErrorCode::RequiredInput));
            cx.notify();
            return;
        }
        self.config.ai.model = model;
        self.config.ai.base_url = base_url;
        self.apply_preferences(cx);
        self.info = Some("AI 配置已保存".into());
        cx.notify();
    }

    fn save_ai_key(&mut self, cx: &mut Context<Self>) {
        let value = self.ai_api_key.read(cx).value().trim().to_string();
        if value.is_empty() || !value.bytes().all(|c| c.is_ascii_graphic()) {
            self.error = Some(UiError::local(ErrorCode::InvalidCredential));
            cx.notify();
            return;
        }
        let provider = self.config.ai.provider.clone();
        let key = ai_credential_key(&provider);
        let task = cx.write_credentials(&key, &provider, value.as_bytes());
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |w, cx| {
                    w.error = None;
                    w.info = Some("API Key 已保存到系统凭据管理器".into());
                    cx.notify();
                });
            }
            Err(_) => {
                let _ = weak.update(cx, |w, cx| {
                    w.error = Some(UiError::local(ErrorCode::CredentialFailed));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn delete_ai_key(&mut self, cx: &mut Context<Self>) {
        let provider = self.config.ai.provider.clone();
        let key = ai_credential_key(&provider);
        let task = cx.delete_credentials(&key);
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |w, cx| {
                    w.error = None;
                    w.info = Some("API Key 已删除".into());
                    cx.notify();
                });
            }
            Err(_) => {
                let _ = weak.update(cx, |w, cx| {
                    w.error = Some(UiError::local(ErrorCode::CredentialFailed));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
