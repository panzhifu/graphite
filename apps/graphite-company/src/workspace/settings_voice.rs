//! Voice input settings page: local sherpa-onnx or cloud OpenAI-compatible
//! transcription. Secrets live in the system credential manager.

use super::{Workspace, settings::dropdown_item};
use crate::ui_error::UiError;

pub(crate) fn voice_credential_key() -> &'static str {
    "graphite://voice/cloud"
}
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

#[cfg(target_os = "windows")]
fn windows_speech_locales() -> &'static [(String, String)] {
    static LOCALES: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    LOCALES.get_or_init(pg_canvas_ui::voice::system_speech_locales)
}

#[cfg(target_os = "windows")]
fn windows_locale_hint(language: &str) -> String {
    let lowered = language.trim().to_ascii_lowercase();
    let requested: String = match lowered.as_str() {
        "" => return String::new(),
        "zh" | "zh-en" => "zh-CN".into(),
        "en" => "en-US".into(),
        other => other.to_owned(),
    };
    let locales = windows_speech_locales();
    if locales.is_empty() {
        return "未检测到 Windows 听写语音包：请在“设置 → 时间和语言 → 语音”安装语音包，并开启“在线语音识别”隐私设置。".into();
    }
    let available = locales.iter().any(|(tag, _)| {
        tag.eq_ignore_ascii_case(&requested)
            || tag
                .to_ascii_lowercase()
                .starts_with(&format!("{}-", requested.to_ascii_lowercase()))
    });
    let list = locales
        .iter()
        .map(|(tag, name)| format!("{tag}（{name}）"))
        .collect::<Vec<_>>()
        .join("、");
    if available {
        format!("当前语言对应 Windows 语音包：{requested}。已安装：{list}")
    } else {
        format!("当前语言 {requested} 未安装 Windows 语音包，听写按钮可能不可用。已安装：{list}")
    }
}

#[cfg(target_os = "windows")]
fn windows_dictation_item(weak: &WeakEntity<Workspace>) -> SettingItem {
    let weak = weak.clone();
    SettingItem::render(move |_, _, cx| {
        let language = weak
            .read_with(cx, |workspace, _| workspace.config.voice.language.clone())
            .unwrap_or_else(|_| "zh".into());
        let hint = windows_locale_hint(&language);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .child("Windows 本地模式直接调用系统听写（Windows.Media.SpeechRecognition），不需要 sherpa-onnx 模型目录或云端 API Key。"),
            )
            .child(div().text_xs().child(hint))
            .into_any_element()
    })
    .keywords(["Windows", "听写", "语音识别", "语音包"])
}
use pg_error::ErrorCode;
use std::sync::{Arc, Mutex};

impl Workspace {
    pub(crate) fn voice_inputs(
        config: &pg_config::AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (
        Entity<InputState>,
        Entity<InputState>,
        Entity<InputState>,
        Entity<InputState>,
    ) {
        let local_dir = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(config.voice.local_model_dir.clone(), window, cx);
            input
        });
        let cloud_base = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(config.voice.cloud_base_url.clone(), window, cx);
            input
        });
        let cloud_model = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(config.voice.cloud_model.clone(), window, cx);
            input
        });
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        (local_dir, cloud_base, cloud_model, api_key)
    }

    pub(crate) fn voice_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let local_label = if cfg!(target_os = "linux") {
            "本地离线（sherpa-onnx 模型）"
        } else if cfg!(target_os = "macos") {
            "系统语音识别（macOS 离线）"
        } else if cfg!(target_os = "windows") {
            "系统语音识别（Windows 听写）"
        } else {
            "本地离线语音识别"
        };
        let provider = dropdown_item(
            "识别方式",
            weak,
            |w| w.config.voice.provider.clone().into(),
            |w, value: SharedString| {
                w.config.voice.provider = match value.as_ref() {
                    "cloud" => pg_config::VOICE_PROVIDER_CLOUD.into(),
                    _ => pg_config::VOICE_PROVIDER_LOCAL.into(),
                };
            },
            vec![
                (pg_config::VOICE_PROVIDER_LOCAL.into(), local_label.into()),
                (
                    pg_config::VOICE_PROVIDER_CLOUD.into(),
                    "云端 API（OpenAI 兼容转写）".into(),
                ),
            ],
        );
        let language = dropdown_item(
            "识别语言",
            weak,
            |w| w.config.voice.language.clone().into(),
            |w, value: SharedString| w.config.voice.language = value.to_string(),
            vec![
                ("zh".into(), "中文".into()),
                ("zh-en".into(), "中英混合".into()),
                ("en".into(), "English".into()),
            ],
        );

        let local_field = self.voice_local_dir.clone();
        let save_local_weak = weak.clone();
        let last_local = Arc::new(Mutex::new(self.config.voice.local_model_dir.clone()));
        let local = SettingItem::render(move |_, window, cx| {
            let input = local_field.clone();
            let save = save_local_weak.clone();
            if let Ok(value) = save.read_with(cx, |w, _| w.config.voice.local_model_dir.clone()) {
                let mut last = last_local.lock().unwrap();
                if value != *last {
                    input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                    *last = value;
                }
            }
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .child("留空自动使用本机已安装的 sherpa-onnx 模型目录；Linux 本地识别会边说边显示文字（流式）。"),
                )
                .child(Input::new(&input))
                .child(
                    Button::new("voice-save-local")
                        .primary()
                        .label("保存本地设置")
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |w, cx| w.save_voice_settings(cx));
                        }),
                )
                .into_any_element()
        })
        .keywords(["本地语音", "模型目录", "sherpa-onnx"]);

        let cloud_base_field = self.voice_cloud_base.clone();
        let cloud_model_field = self.voice_cloud_model.clone();
        let save_cloud_weak = weak.clone();
        let last_cloud = Arc::new(Mutex::new((
            self.config.voice.cloud_base_url.clone(),
            self.config.voice.cloud_model.clone(),
        )));
        let cloud = SettingItem::render(move |_, window, cx| {
            let base = cloud_base_field.clone();
            let model = cloud_model_field.clone();
            let save = save_cloud_weak.clone();
            if let Ok((cfg_base, cfg_model)) = save.read_with(cx, |w, _| {
                (
                    w.config.voice.cloud_base_url.clone(),
                    w.config.voice.cloud_model.clone(),
                )
            }) {
                let mut last = last_cloud.lock().unwrap();
                if (cfg_base.clone(), cfg_model.clone()) != *last {
                    base.update(cx, |input, cx| {
                        input.set_value(cfg_base.clone(), window, cx)
                    });
                    model.update(cx, |input, cx| {
                        input.set_value(cfg_model.clone(), window, cx)
                    });
                    *last = (cfg_base, cfg_model);
                }
            }
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child("API 地址"))
                .child(Input::new(&base))
                .child(div().text_sm().child("转写模型"))
                .child(Input::new(&model))
                .child(
                    Button::new("voice-save-cloud")
                        .primary()
                        .label("保存云端设置")
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |w, cx| w.save_voice_settings(cx));
                        }),
                )
                .into_any_element()
        })
        .keywords(["云端语音", "API 地址", "转写模型"]);

        let key_field = self.voice_api_key.clone();
        let save_key_weak = weak.clone();
        let delete_key_weak = weak.clone();
        let api_key = SettingItem::render(move |_, _, _| {
            let key = key_field.clone();
            let save = save_key_weak.clone();
            let delete = delete_key_weak.clone();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .child("云端转写的 API Key 保存在系统凭据管理器，不写入 config.json。"),
                )
                .child(Input::new(&key))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("voice-save-key")
                                .primary()
                                .label("保存 API Key")
                                .on_click(move |_, _, cx| {
                                    let _ = save.update(cx, |w, cx| w.save_voice_key(cx));
                                }),
                        )
                        .child(
                            Button::new("voice-delete-key")
                                .label("删除 API Key")
                                .on_click(move |_, _, cx| {
                                    let _ = delete.update(cx, |w, cx| w.delete_voice_key(cx));
                                }),
                        ),
                )
                .into_any_element()
        })
        .keywords(["语音 API Key", "语音凭据"]);

        let mut groups = vec![SettingGroup::new().items([provider, language])];
        if cfg!(target_os = "linux") {
            groups.push(SettingGroup::new().title("本地识别").item(local));
        }
        #[cfg(target_os = "windows")]
        groups.push(
            SettingGroup::new()
                .title("Windows 系统听写")
                .item(windows_dictation_item(weak)),
        );
        groups.push(
            SettingGroup::new()
                .title("云端识别")
                .items([cloud, api_key]),
        );
        SettingPage::new("语音输入").groups(groups)
    }

    fn save_voice_settings(&mut self, cx: &mut Context<Self>) {
        self.config.voice.local_model_dir =
            self.voice_local_dir.read(cx).value().trim().to_string();
        let base_url = self.voice_cloud_base.read(cx).value().trim().to_string();
        let model = self.voice_cloud_model.read(cx).value().trim().to_string();
        if matches!(self.config.voice.provider.as_str(), "cloud")
            && (base_url.is_empty() || model.is_empty())
        {
            self.error = Some(UiError::local(ErrorCode::RequiredInput));
            cx.notify();
            return;
        }
        if !base_url.is_empty() {
            self.config.voice.cloud_base_url = base_url;
        }
        if !model.is_empty() {
            self.config.voice.cloud_model = model;
        }
        self.apply_preferences(cx);
        self.info = Some("语音配置已保存".into());
        cx.notify();
    }

    fn save_voice_key(&mut self, cx: &mut Context<Self>) {
        let value = self.voice_api_key.read(cx).value().trim().to_string();
        if value.is_empty() || !value.bytes().all(|c| c.is_ascii_graphic()) {
            self.error = Some(UiError::local(ErrorCode::InvalidCredential));
            cx.notify();
            return;
        }
        let key = voice_credential_key();
        let task = cx.write_credentials(key, "voice", value.as_bytes());
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |w, cx| {
                    w.error = None;
                    w.info = Some("语音 API Key 已保存到系统凭据管理器".into());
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

    fn delete_voice_key(&mut self, cx: &mut Context<Self>) {
        let key = voice_credential_key();
        let task = cx.delete_credentials(key);
        cx.spawn(async move |weak, cx| match task.await {
            Ok(_) => {
                let _ = weak.update(cx, |w, cx| {
                    w.error = None;
                    w.info = Some("语音 API Key 已删除".into());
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
