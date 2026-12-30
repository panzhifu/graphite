//! Voice input/output settings page for the company workbench.

use super::EmployeeView;
use super::settings::dropdown_item;
use crate::ui_error::UiError;
use gpui_kit::{
    App, AppContext as _, Context, IntoElement, ParentElement, Styled, WeakEntity, Window,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        setting::{SettingGroup, SettingItem, SettingPage},
    },
    div,
};
use pg_config::{
    TTS_PROVIDER_CLOUD, TTS_PROVIDER_OFF, TTS_PROVIDER_SYSTEM, VOICE_PROVIDER_CLOUD,
    VOICE_PROVIDER_LOCAL,
};
use pg_error::ErrorCode;

pub(super) const VOICE_CREDENTIAL_KEY: &str = "graphite://voice/cloud";

pub(super) struct VoiceInputs {
    local_model: gpui_kit::Entity<InputState>,
    cloud_base: gpui_kit::Entity<InputState>,
    cloud_model: gpui_kit::Entity<InputState>,
    tts_voice: gpui_kit::Entity<InputState>,
    tts_model: gpui_kit::Entity<InputState>,
    tts_base: gpui_kit::Entity<InputState>,
    api_key: gpui_kit::Entity<InputState>,
}

impl VoiceInputs {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EmployeeView>) -> Self {
        let mut input = |cx: &mut Context<EmployeeView>| cx.new(|cx| InputState::new(window, cx));
        Self {
            local_model: input(cx),
            cloud_base: input(cx),
            cloud_model: input(cx),
            tts_voice: input(cx),
            tts_model: input(cx),
            tts_base: input(cx),
            api_key: cx.new(|cx| InputState::new(window, cx).masked(true)),
        }
    }
}

impl EmployeeView {
    pub(super) fn sync_voice_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let voice = self.config.voice.clone();
        self.voice_inputs.local_model.update(cx, |input, cx| {
            input.set_value(voice.local_model_dir.clone(), window, cx)
        });
        self.voice_inputs.cloud_base.update(cx, |input, cx| {
            input.set_value(voice.cloud_base_url.clone(), window, cx)
        });
        self.voice_inputs.cloud_model.update(cx, |input, cx| {
            input.set_value(voice.cloud_model.clone(), window, cx)
        });
        self.voice_inputs.tts_voice.update(cx, |input, cx| {
            input.set_value(voice.tts_voice.clone(), window, cx)
        });
        self.voice_inputs.tts_model.update(cx, |input, cx| {
            input.set_value(voice.tts_model.clone(), window, cx)
        });
        self.voice_inputs.tts_base.update(cx, |input, cx| {
            input.set_value(voice.tts_base_url.clone(), window, cx)
        });
    }

    pub(super) fn save_voice_settings(&mut self, cx: &mut Context<Self>) {
        let value = |input: &gpui_kit::Entity<InputState>, cx: &App| {
            input.read(cx).value().trim().to_owned()
        };
        let voice = &mut self.config.voice;
        voice.local_model_dir = value(&self.voice_inputs.local_model, cx);
        voice.cloud_base_url = value(&self.voice_inputs.cloud_base, cx);
        voice.cloud_model = value(&self.voice_inputs.cloud_model, cx);
        voice.tts_voice = value(&self.voice_inputs.tts_voice, cx);
        voice.tts_model = value(&self.voice_inputs.tts_model, cx);
        voice.tts_base_url = value(&self.voice_inputs.tts_base, cx);
        self.apply_settings(cx);
        let config = self.config.voice.clone();
        let key = self.voice_api_key.clone();
        self.tts.update_config(config.clone(), key.clone());
        #[cfg(feature = "agent")]
        self.update_chat_voice_config(config, key, cx);
        self.settings_info = Some("语音设置已保存".into());
        cx.notify();
    }

    pub(super) fn save_voice_key(&mut self, cx: &mut Context<Self>) {
        let key_value = self.voice_inputs.api_key.read(cx).value().trim().to_owned();
        if key_value.is_empty() || !key_value.bytes().all(|c| c.is_ascii_graphic()) {
            self.settings_error = Some(UiError::local(ErrorCode::InvalidCredential));
            self.settings_info = None;
            cx.notify();
            return;
        }
        let task = cx.write_credentials(VOICE_CREDENTIAL_KEY, "voice", key_value.as_bytes());
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |view, cx| {
                    view.voice_api_key = Some(key_value.clone());
                    view.tts
                        .update_config(view.config.voice.clone(), Some(key_value));
                    view.settings_error = None;
                    view.settings_info = Some("语音 API Key 已保存".into());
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
    }

    pub(super) fn delete_voice_key(&mut self, cx: &mut Context<Self>) {
        let task = cx.delete_credentials(VOICE_CREDENTIAL_KEY);
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |view, cx| {
                    view.voice_api_key = None;
                    view.tts.update_config(view.config.voice.clone(), None);
                    view.settings_error = None;
                    view.settings_info = Some("语音 API Key 已删除".into());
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
    }

    pub(super) fn voice_settings_page(&self, weak: &WeakEntity<EmployeeView>) -> SettingPage {
        let stt_provider = dropdown_item(
            "识别方式",
            weak,
            |view| view.config.voice.provider.clone().into(),
            |view, value, cx| {
                view.config.voice.provider = match value.as_ref() {
                    VOICE_PROVIDER_CLOUD => VOICE_PROVIDER_CLOUD.into(),
                    _ => VOICE_PROVIDER_LOCAL.into(),
                };
                view.apply_settings(cx);
            },
            vec![
                (VOICE_PROVIDER_LOCAL.into(), "本地离线".into()),
                (VOICE_PROVIDER_CLOUD.into(), "云端 API".into()),
            ],
        );
        let language = dropdown_item(
            "识别语言",
            weak,
            |view| view.config.voice.language.clone().into(),
            |view, value, cx| {
                view.config.voice.language = value.to_string();
                view.apply_settings(cx);
            },
            vec![
                ("zh".into(), "中文".into()),
                ("zh-en".into(), "中英混合".into()),
                ("en".into(), "English".into()),
            ],
        );
        let tts_provider = dropdown_item(
            "朗读方式",
            weak,
            |view| {
                let provider = view.config.voice.tts_provider.trim();
                if provider.is_empty() {
                    TTS_PROVIDER_SYSTEM.into()
                } else {
                    provider.into()
                }
            },
            |view, value, cx| {
                view.config.voice.tts_provider = value.to_string();
                view.apply_settings(cx);
                view.tts
                    .update_config(view.config.voice.clone(), view.voice_api_key.clone());
            },
            vec![
                (TTS_PROVIDER_SYSTEM.into(), "系统语音".into()),
                (TTS_PROVIDER_CLOUD.into(), "云端 API".into()),
                (TTS_PROVIDER_OFF.into(), "关闭".into()),
            ],
        );

        let inputs = self.voice_inputs.local_model.clone();
        let cloud_base = self.voice_inputs.cloud_base.clone();
        let cloud_model = self.voice_inputs.cloud_model.clone();
        let tts_voice = self.voice_inputs.tts_voice.clone();
        let tts_model = self.voice_inputs.tts_model.clone();
        let tts_base = self.voice_inputs.tts_base.clone();
        let save_weak = weak.clone();
        let fields = SettingItem::render(move |_, _, _| {
            let save = save_weak.clone();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child("本地模型目录（留空自动发现）"))
                .child(Input::new(&inputs))
                .child(div().text_sm().child("云端转写地址"))
                .child(Input::new(&cloud_base))
                .child(div().text_sm().child("云端转写模型"))
                .child(Input::new(&cloud_model))
                .child(div().text_sm().child("系统音色 / 云端 voice"))
                .child(Input::new(&tts_voice))
                .child(div().text_sm().child("云端朗读模型"))
                .child(Input::new(&tts_model))
                .child(div().text_sm().child("云端朗读地址（留空复用转写地址）"))
                .child(Input::new(&tts_base))
                .child(
                    Button::new("voice-save-settings")
                        .primary()
                        .label("保存语音设置")
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |view, cx| view.save_voice_settings(cx));
                        }),
                )
                .into_any_element()
        })
        .keywords(["语音", "朗读", "TTS", "识别", "sherpa"]);

        let key_input = self.voice_inputs.api_key.clone();
        let key_save = weak.clone();
        let key_delete = weak.clone();
        let api_key = SettingItem::render(move |_, _, _| {
            let save = key_save.clone();
            let delete = key_delete.clone();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .child("云端语音识别/朗读共用凭据，保存在系统凭据管理器。"),
                )
                .child(Input::new(&key_input))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("voice-save-key")
                                .primary()
                                .label("保存 API Key")
                                .on_click(move |_, _, cx| {
                                    let _ = save.update(cx, |view, cx| view.save_voice_key(cx));
                                }),
                        )
                        .child(
                            Button::new("voice-delete-key")
                                .label("删除 API Key")
                                .on_click(move |_, _, cx| {
                                    let _ = delete.update(cx, |view, cx| view.delete_voice_key(cx));
                                }),
                        ),
                )
                .into_any_element()
        })
        .keywords(["语音", "API Key", "凭据"]);

        SettingPage::new("语音")
            .description("语音识别与朗读设置；快捷键 Ctrl+Shift+Space 切换录音。")
            .groups([
                SettingGroup::new()
                    .title("语音识别")
                    .items([stt_provider, language]),
                SettingGroup::new().title("语音朗读").items([tts_provider]),
                SettingGroup::new().title("详细配置").items([fields]),
                SettingGroup::new().title("凭据").items([api_key]),
            ])
    }
}
