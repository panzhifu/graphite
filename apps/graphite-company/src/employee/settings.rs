//! Company workbench settings dialog, built on gpui-kit's `Settings` component.
//! Changes persist immediately into the shared `config.json`.

use super::EmployeeView;
use crate::i18n::Language;
use crate::ui_error::UiError;
#[cfg(feature = "agent")]
use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
#[cfg(feature = "agent")]
use pg_config::{
    AGENT_BACKEND_ACP, AGENT_BACKEND_BUILTIN, AGENT_BACKEND_CLAUDE_CODE, AGENT_BACKEND_CODEX,
    AI_API_ANTHROPIC_MESSAGES, AI_API_GOOGLE_GENERATIVE_AI, AI_API_OPENAI_COMPLETIONS,
    AI_API_OPENAI_RESPONSES, AI_PROVIDER_ANTHROPIC, AI_PROVIDER_DEEPSEEK, AI_PROVIDER_GOOGLE,
    AI_PROVIDER_MOONSHOT, AI_PROVIDER_OLLAMA, AI_PROVIDER_OPENAI, AI_PROVIDER_OPENAI_COMPATIBLE,
    AI_PROVIDER_OPENROUTER, AI_PROVIDER_QWEN, AI_PROVIDER_ZAI, AiConfig,
};
#[cfg(feature = "agent")]
use pg_error::ErrorCode;
#[cfg(feature = "agent")]
use std::sync::{Arc, Mutex};

#[cfg(feature = "agent")]
fn ai_credential_key(provider: &str) -> String {
    match provider {
        AI_PROVIDER_DEEPSEEK => "graphite://agent/deepseek".into(),
        other => format!("graphite://agent/{other}"),
    }
}

fn read_only_item(label: &'static str, value: String) -> SettingItem {
    SettingItem::new(
        label,
        SettingField::render(move |_, _, cx| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(value.clone())
        }),
    )
}

pub(super) fn dropdown_item(
    label: &'static str,
    weak: &WeakEntity<EmployeeView>,
    read: impl Fn(&EmployeeView) -> SharedString + 'static,
    write: impl Fn(&mut EmployeeView, SharedString, &mut Context<EmployeeView>) + 'static,
    options: Vec<(SharedString, SharedString)>,
) -> SettingItem {
    let read_weak = weak.clone();
    let write_weak = weak.clone();
    SettingItem::new(
        label,
        SettingField::dropdown(
            options,
            move |cx: &App| {
                read_weak
                    .read_with(cx, |view, _| read(view))
                    .unwrap_or_default()
            },
            move |value: SharedString, cx: &mut App| {
                let _ = write_weak.update(cx, |view, cx| write(view, value, cx));
            },
        ),
    )
}

impl EmployeeView {
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use pg_config::ConfigStore as _;
        if let Ok(config) = pg_config::FileConfigStore::with_default_directory().load() {
            self.config = config;
            #[cfg(feature = "agent")]
            {
                self.chat.invalidate_metrics();
            }
        }
        self.ai_model.update(cx, |input, cx| {
            input.set_value(self.config.ai.model.clone(), window, cx)
        });
        self.ai_base_url.update(cx, |input, cx| {
            input.set_value(self.config.ai.base_url.clone(), window, cx)
        });
        self.ai_agent_command.update(cx, |input, cx| {
            input.set_value(self.config.ai.agent_command.clone(), window, cx)
        });
        self.ai_agent_workdir.update(cx, |input, cx| {
            input.set_value(self.config.ai.agent_workdir.clone(), window, cx)
        });
        self.sync_voice_inputs(window, cx);
        self.settings_error = None;
        self.settings_info = None;
        self.reload_permission_summary();
        self.settings_open = true;
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        cx.notify();
    }

    fn persist_settings(&mut self) -> Result<(), UiError> {
        let appearance = self.config.appearance.clone();
        let ai = self.config.ai.clone();
        let context = self.config.context.clone();
        let voice = self.config.voice.clone();
        let updated = pg_config::update(
            &pg_config::FileConfigStore::with_default_directory(),
            |config| {
                config.appearance = appearance.clone();
                config.ai = ai.clone();
                config.context = context.clone();
                config.voice = voice.clone();
            },
        )
        .map_err(UiError::from)?;
        self.config.appearance = updated.appearance;
        self.config.ai = updated.ai;
        self.config.context = updated.context;
        self.config.voice = updated.voice;
        #[cfg(feature = "agent")]
        {
            self.chat.invalidate_metrics();
        }
        Ok(())
    }

    pub(crate) fn apply_settings(&mut self, cx: &mut App) {
        if let Err(error) = self.persist_settings() {
            self.settings_error = Some(error);
            self.settings_info = None;
            cx.refresh_windows();
            return;
        }
        self.settings_error = None;
        let mode =
            crate::theme::mode_from_config(&self.config.appearance.theme, cx.window_appearance());
        crate::theme::apply_theme(&self.config.appearance.theme_variant, mode, cx);
        cx.refresh_windows();
    }

    fn set_language(&mut self, value: String, cx: &mut Context<Self>) {
        self.config.appearance.locale = value.clone();
        self.apply_settings(cx);
        let language = Language::parse(&value);
        let plugins = pg_model::PluginRegistry::new();
        crate::i18n::activate_with_plugins(language, &plugins, cx);
        cx.notify();
    }

    #[cfg(feature = "agent")]
    fn save_ai_settings(&mut self, cx: &mut Context<Self>) {
        let model = self.ai_model.read(cx).value().trim().to_owned();
        let base_url = self.ai_base_url.read(cx).value().trim().to_owned();
        if model.is_empty() || base_url.is_empty() {
            self.settings_error = Some(UiError::local(ErrorCode::RequiredInput));
            self.settings_info = None;
            cx.notify();
            return;
        }
        self.config.ai.model = model;
        self.config.ai.base_url = base_url;
        self.config.ai.agent_command = self.ai_agent_command.read(cx).value().trim().to_owned();
        self.config.ai.agent_workdir = self.ai_agent_workdir.read(cx).value().trim().to_owned();
        self.apply_settings(cx);
        self.configure_message_worker(cx);
        self.settings_info = Some("AI 配置已保存".into());
        cx.notify();
    }

    #[cfg(feature = "agent")]
    fn save_ai_key(&mut self, cx: &mut Context<Self>) {
        let value = self.ai_api_key.read(cx).value().trim().to_owned();
        if value.is_empty() || !value.bytes().all(|c| c.is_ascii_graphic()) {
            self.settings_error = Some(UiError::local(ErrorCode::InvalidCredential));
            self.settings_info = None;
            cx.notify();
            return;
        }
        let provider = self.config.ai.provider.clone();
        let key = ai_credential_key(&provider);
        let task = cx.write_credentials(&key, &provider, value.as_bytes());
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |view, cx| {
                    view.settings_error = None;
                    view.settings_info = Some("API Key 已保存到系统凭据管理器".into());
                    view.configure_message_worker(cx);
                    cx.notify();
                });
            }
            Err(_) => {
                let _ = weak.update(cx, |view, cx| {
                    view.settings_error = Some(UiError::local(ErrorCode::CredentialFailed));
                    view.settings_info = None;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    #[cfg(feature = "agent")]
    fn delete_ai_key(&mut self, cx: &mut Context<Self>) {
        let provider = self.config.ai.provider.clone();
        let key = ai_credential_key(&provider);
        let task = cx.delete_credentials(&key);
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |view, cx| {
                    view.settings_error = None;
                    view.settings_info = Some("API Key 已删除".into());
                    view.configure_message_worker(cx);
                    cx.notify();
                });
            }
            Err(_) => {
                let _ = weak.update(cx, |view, cx| {
                    view.settings_error = Some(UiError::local(ErrorCode::CredentialFailed));
                    view.settings_info = None;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn settings_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = crate::i18n::ui();
        let weak = cx.weak_entity();
        let mut pages = vec![
            self.general_settings_page(&weak),
            self.company_settings_page(&weak),
        ];
        #[cfg(feature = "agent")]
        pages.push(self.ai_settings_page(&weak));
        pages.push(self.voice_settings_page(&weak));
        pages.push(self.about_settings_page(&weak));
        // Keep the page list extensible for future company-specific settings.
        let settings = Settings::new("employee-settings")
            .pages(pages.drain(..))
            .sidebar_width(px(170.));
        let mut modal = v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(gpui_kit::black().alpha(0.4))
            .child(
                div()
                    .w(px(780.))
                    .max_w_full()
                    .h(px(540.))
                    .max_h_full()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_xl()
                    .shadow_lg()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(ui.settings),
                            )
                            .child(
                                Button::new("settings-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.close_settings(cx)),
                                    ),
                            ),
                    )
                    .child(div().flex_1().min_h_0().child(settings)),
            );
        if let Some(error) = &self.settings_error {
            modal = modal.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error.message()),
            );
        } else if let Some(info) = &self.settings_info {
            modal = modal.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().success)
                    .child(info.clone()),
            );
        }
        modal.into_any_element()
    }

    fn general_settings_page(&self, weak: &WeakEntity<EmployeeView>) -> SettingPage {
        let ui = crate::i18n::ui();
        let languages: Vec<(SharedString, SharedString)> = Language::ALL
            .iter()
            .map(|lang| (lang.code().into(), lang.name().into()))
            .collect();
        let language = dropdown_item(
            ui.language,
            weak,
            |_| crate::i18n::current().code().into(),
            |view, value, cx| view.set_language(value.to_string(), cx),
            languages,
        );
        let theme = dropdown_item(
            ui.theme,
            weak,
            |view| view.config.appearance.theme.clone().into(),
            |view, value, cx| {
                view.config.appearance.theme = value.to_string();
                view.apply_settings(cx);
            },
            vec![
                ("system".into(), ui.theme_system.into()),
                ("light".into(), ui.theme_light.into()),
                ("dark".into(), ui.theme_dark.into()),
            ],
        );
        let theme_variant = dropdown_item(
            ui.theme_variant,
            weak,
            |view| view.config.appearance.theme_variant.clone().into(),
            |view, value, cx| {
                view.config.appearance.theme_variant = value.to_string();
                view.apply_settings(cx);
            },
            pg_canvas_ui::theme::PRESET_THEMES
                .iter()
                .map(|name| ((*name).into(), (*name).into()))
                .collect(),
        );
        let font_size = dropdown_item(
            ui.font_size,
            weak,
            |view| format!("{} px", view.config.appearance.font_size).into(),
            |view, value, cx| {
                view.config.appearance.font_size =
                    value.trim_end_matches(" px").parse().unwrap_or(14);
                view.apply_settings(cx);
            },
            vec![
                ("12 px".into(), "12 px".into()),
                ("14 px".into(), "14 px".into()),
                ("16 px".into(), "16 px".into()),
                ("18 px".into(), "18 px".into()),
                ("20 px".into(), "20 px".into()),
                ("24 px".into(), "24 px".into()),
            ],
        );
        SettingPage::new(ui.settings_general).groups([
            SettingGroup::new().title(ui.language).item(language),
            SettingGroup::new()
                .title(ui.appearance_group)
                .items([theme, theme_variant, font_size]),
        ])
    }

    fn reload_permission_summary(&mut self) {
        let database =
            pg_config::FileConfigStore::default_directory().join("agent-company/agent_company.db");
        let Ok(store) = crate::company_workbench::permissions::CompanyPermissions::open(&database)
        else {
            self.permission_levels.clear();
            self.permission_audit.clear();
            self.sandbox_mode = pg_shell::SandboxMode::from_env().as_str().to_owned();
            return;
        };
        self.sandbox_mode = store
            .default_sandbox_mode()
            .ok()
            .flatten()
            .and_then(|mode| pg_shell::SandboxMode::parse(&mode))
            .unwrap_or_else(pg_shell::SandboxMode::from_env)
            .as_str()
            .to_owned();
        self.permission_levels = store
            .levels()
            .map(|levels| {
                levels
                    .into_iter()
                    .map(|level| {
                        (
                            level.level,
                            level.name,
                            level.capabilities.into_iter().collect(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.permission_audit = store
            .audit(5)
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| {
                        format!(
                            "{} · {} · {} · {}",
                            entry.actor,
                            entry.target,
                            entry.action,
                            entry.capability.as_deref().unwrap_or("-")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    fn set_default_sandbox_mode(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(mode) = pg_shell::SandboxMode::parse(&value) else {
            return;
        };
        let database =
            pg_config::FileConfigStore::default_directory().join("agent-company/agent_company.db");
        let result = crate::company_workbench::permissions::CompanyPermissions::open(&database)
            .and_then(|mut store| {
                store.set_default_sandbox_mode(mode.as_str())?;
                store.record_audit(
                    "operator",
                    "sandbox:default",
                    "sandbox.mode.default",
                    Some("developer.shell"),
                    Some(mode.as_str()),
                )
            });
        match result {
            Ok(()) => {
                self.sandbox_mode = mode.as_str().to_owned();
                self.settings_error = None;
                self.settings_info = Some("已保存默认 Shell 沙箱模式".into());
                self.reload_permission_summary();
            }
            Err(error) => {
                self.settings_error = Some(UiError::from_app(&error));
                self.settings_info = None;
            }
        }
        cx.notify();
    }

    fn company_settings_page(&self, weak: &WeakEntity<EmployeeView>) -> SettingPage {
        let sandbox = dropdown_item(
            "Shell 沙箱默认模式",
            weak,
            |view| view.sandbox_mode.clone().into(),
            |view, value, cx| view.set_default_sandbox_mode(value.to_string(), cx),
            vec![
                ("read-only".into(), "只读".into()),
                ("workspace-write".into(), "工作区可写".into()),
                ("danger-full-access".into(), "完全访问".into()),
            ],
        );
        let root = pg_config::FileConfigStore::default_directory();
        let overview = root.join("agent-company/overview");
        let database = root.join("agent-company/agent_company.db");
        let documents = root.join("agent-company/company_documents.graphite");
        let config = root.join("config.json");
        let mcp_config = root.join("mcp.json");
        let levels = if self.permission_levels.is_empty() {
            "暂无权限等级数据".to_owned()
        } else {
            self.permission_levels
                .iter()
                .map(|(level, name, caps)| format!("L{level} {name} · {} 项能力", caps.len()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let audit = if self.permission_audit.is_empty() {
            "暂无审计记录".to_owned()
        } else {
            self.permission_audit.join("\n")
        };
        SettingPage::new("公司工作台")
            .description("公司工作台专属设置。权限变更由操作者或总智能体通过 company.permission 工具写入审计。")
            .group(SettingGroup::new().title("数据位置").items([
                read_only_item("配置目录", root.display().to_string()),
                read_only_item("配置文件", config.display().to_string()),
                read_only_item("MCP 配置", mcp_config.display().to_string()),
                read_only_item("总览目录", overview.display().to_string()),
                read_only_item("指针数据库", database.display().to_string()),
                read_only_item("公司文档画布", documents.display().to_string()),
            ]))
            .group(SettingGroup::new().title("权限等级").items([
                read_only_item("等级与默认能力", levels),
            ]))
            .group(SettingGroup::new().title("Shell 沙箱").items([sandbox]))
            .group(SettingGroup::new().title("最近公司审计").items([
                read_only_item("审计记录", audit),
            ]))
    }

    #[cfg(feature = "agent")]
    fn ai_settings_page(&self, weak: &WeakEntity<EmployeeView>) -> SettingPage {
        let ui = crate::i18n::ui();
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
            |view| view.config.ai.provider.clone().into(),
            |view, value, cx| {
                view.config.ai = AiConfig::default_for_provider(&value);
                view.apply_settings(cx);
                view.configure_message_worker(cx);
            },
            providers,
        );
        let api = dropdown_item(
            "API 协议",
            weak,
            |view| view.config.ai.api.clone().into(),
            |view, value, cx| {
                view.config.ai.api = value.to_string();
                view.apply_settings(cx);
            },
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
        let backend = dropdown_item(
            "员工 Agent 后端",
            weak,
            |view| view.config.ai.agent_backend.clone().into(),
            |view, value, cx| {
                view.config.ai.agent_backend = value.to_string();
                view.apply_settings(cx);
                view.configure_message_worker(cx);
            },
            vec![
                (AGENT_BACKEND_BUILTIN.into(), "内置 AgentLoop".into()),
                (AGENT_BACKEND_CLAUDE_CODE.into(), "Claude Code".into()),
                (AGENT_BACKEND_CODEX.into(), "Codex".into()),
                (AGENT_BACKEND_ACP.into(), "ACP Agent".into()),
            ],
        );
        let permission = dropdown_item(
            ui.ai_permission,
            weak,
            |view| view.config.ai.permission_mode.clone().into(),
            |view, value, cx| {
                view.config.ai.permission_mode = value.to_string();
                view.apply_settings(cx);
            },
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
            |view| view.config.ai.reasoning_effort.clone().into(),
            |view, value, cx| {
                view.config.ai.reasoning_effort = value.to_string();
                view.apply_settings(cx);
                view.configure_message_worker(cx);
            },
            crate::ai_settings::reasoning_effort_options(&self.config.ai),
        );
        let model_field = self.ai_model.clone();
        let base_url_field = self.ai_base_url.clone();
        let command_field = self.ai_agent_command.clone();
        let workdir_field = self.ai_agent_workdir.clone();
        let save_weak = weak.clone();
        let last_synced = Arc::new(Mutex::new((
            self.config.ai.model.clone(),
            self.config.ai.base_url.clone(),
            self.config.ai.agent_command.clone(),
            self.config.ai.agent_workdir.clone(),
        )));
        let endpoint = SettingItem::render(move |_, window, cx| {
            let model = model_field.clone();
            let base_url = base_url_field.clone();
            let command = command_field.clone();
            let workdir = workdir_field.clone();
            let values = save_weak.read_with(cx, |view, _| {
                (
                    view.config.ai.model.clone(),
                    view.config.ai.base_url.clone(),
                    view.config.ai.agent_command.clone(),
                    view.config.ai.agent_workdir.clone(),
                )
            });
            if let Ok((cfg_model, cfg_base, cfg_command, cfg_workdir)) = values {
                let mut last = last_synced.lock().unwrap();
                if (
                    cfg_model.clone(),
                    cfg_base.clone(),
                    cfg_command.clone(),
                    cfg_workdir.clone(),
                ) != *last
                {
                    model.update(cx, |input, cx| {
                        input.set_value(cfg_model.clone(), window, cx)
                    });
                    base_url.update(cx, |input, cx| {
                        input.set_value(cfg_base.clone(), window, cx)
                    });
                    command.update(cx, |input, cx| {
                        input.set_value(cfg_command.clone(), window, cx)
                    });
                    workdir.update(cx, |input, cx| {
                        input.set_value(cfg_workdir.clone(), window, cx)
                    });
                    *last = (cfg_model, cfg_base, cfg_command, cfg_workdir);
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
                    div()
                        .text_sm()
                        .child("外部 Agent 命令（空则用 claude / codex；ACP 必填）"),
                )
                .child(Input::new(&command))
                .child(
                    div()
                        .text_sm()
                        .child("外部 Agent 工作目录（空则用首个进行中项目或配置目录）"),
                )
                .child(Input::new(&workdir))
                .child(
                    Button::new("ai-save-settings")
                        .primary()
                        .label(ui.ai_save_settings)
                        .on_click({
                            let w = save_weak.clone();
                            move |_, _, cx| {
                                let _ = w.update(cx, |view, cx| view.save_ai_settings(cx));
                            }
                        }),
                )
                .into_any_element()
        })
        .keywords([
            ui.ai_model,
            ui.ai_base_url,
            "外部 Agent 命令",
            "外部 Agent 工作目录",
            ui.ai_save_settings,
        ]);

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
                                    let _ = save.update(cx, |view, cx| view.save_ai_key(cx));
                                }),
                        )
                        .child(
                            Button::new("ai-delete-key")
                                .label(ui.ai_delete_key)
                                .on_click(move |_, _, cx| {
                                    let _ = delete.update(cx, |view, cx| view.delete_ai_key(cx));
                                }),
                        ),
                )
                .into_any_element()
        })
        .keywords([ui.ai_api_key, ui.ai_save_key, ui.ai_delete_key]);

        SettingPage::new(ui.settings_ai).groups([
            SettingGroup::new()
                .title(ui.ai_provider)
                .items([provider, api, backend]),
            SettingGroup::new().title(ui.ai_model).item(endpoint),
            SettingGroup::new().items([permission, reasoning_effort]),
            SettingGroup::new().title(ui.ai_api_key).item(api_key),
            crate::context_settings::context_budget_group(
                weak,
                |view| view.config.context.clone(),
                |view, policy, cx| {
                    view.config.context = policy;
                    view.apply_settings(cx);
                    view.configure_message_worker(cx);
                },
            ),
            crate::ai_settings::employee_overrides_group(
                weak,
                |view| view.config.ai.employee_overrides.clone(),
                |view, overrides, cx| {
                    view.config.ai.employee_overrides = overrides;
                    view.apply_settings(cx);
                    view.configure_message_worker(cx);
                },
            ),
            crate::ai_settings::agent_environment_group(
                weak,
                |view, cx| view.probe_agent_environment(cx),
                |view, kind, cx| view.login_agent_cli(kind, cx),
                |view, kind, cx| view.update_agent_cli(kind, cx),
            ),
        ])
    }

    fn about_settings_page(&self, _weak: &WeakEntity<EmployeeView>) -> SettingPage {
        let ui = crate::i18n::ui();
        SettingPage::new(ui.settings_about)
            .description("Graphite 公司工作台")
            .group(SettingGroup::new().title(ui.about_app_group).items([
                read_only_item(ui.about_version, env!("CARGO_PKG_VERSION").to_string()),
                read_only_item(
                    ui.about_platform,
                    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
                ),
            ]))
    }
}
