//! Reusable GPUI voice-input component.
//!
//! The trigger is an icon-only microphone button intended to sit inside an
//! input's suffix. While dictating, [`VoicePanel`] shows the live transcript
//! lines and the input waveform above the field. Hosts subscribe to
//! [`VoiceInputEvent`] to insert `Transcript` text into their own input.

mod recognizer;

use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, RenderOnce,
    Window,
    component::{
        ActiveTheme, Sizable as _,
        speech::{
            SpeechButton, SpeechError, SpeechEvent, SpeechState, SpeechStatus, SpeechWaveform,
        },
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_config::VoiceConfig;

use recognizer::make_speech_state;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use gpui_kit::component::speech::SystemRecognizer;

/// Speech recognition locales provided by the operating system recognizer.
pub fn system_speech_locales() -> Vec<(String, String)> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        SystemRecognizer::supported_locales()
            .into_iter()
            .map(|locale| (locale.tag().to_string(), locale.name().to_string()))
            .collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceInputEvent {
    /// A voice session started; callers can snapshot their input baseline.
    Started,
    /// Live recognized text while speaking; callers replace their draft with
    /// `compose_transcript(base, text)`.
    Partial(String),
    /// Final recognized text ready to insert into the caller's input.
    Transcript(String),
    /// The session was cancelled; callers should restore their baseline draft.
    Cancelled,
    /// Recording or transcription failed; the message is display-ready.
    Error(String),
}

/// Join a draft baseline with a streaming transcript without duplicating spaces.
pub fn compose_transcript(base: &str, transcript: &str) -> String {
    let transcript = transcript.trim();
    if transcript.is_empty() {
        return base.to_owned();
    }
    if base.trim().is_empty() {
        transcript.to_owned()
    } else {
        format!("{} {}", base.trim_end(), transcript)
    }
}

/// Replace a host input's draft with voice transcript text and place the
/// caret at the end, so streaming voice updates follow the growing text
/// instead of resetting to the start (as `TextareaState::set_value` does).
pub fn set_voice_input_value<M: gpui_kit::component::input::InputModeKind>(
    input: &mut gpui_kit::base::input::InputBaseState<M>,
    value: impl Into<String>,
    window: &mut Window,
    cx: &mut Context<gpui_kit::base::input::InputBaseState<M>>,
) {
    let value = value.into();
    let end = value.len();
    input.set_value(value, window, cx);
    input.set_selected_range(end..end, cx);
}

pub struct VoiceInput {
    config: VoiceConfig,
    api_key: Option<String>,
    state: Entity<SpeechState>,
    live: String,
    error: Option<String>,
}

impl EventEmitter<VoiceInputEvent> for VoiceInput {}

impl VoiceInput {
    pub fn new(config: VoiceConfig, api_key: Option<String>, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| make_speech_state(&config, api_key.as_deref(), cx));
        let mut this = Self {
            config,
            api_key,
            state,
            live: String::new(),
            error: None,
        };
        this.bind(cx);
        this
    }

    fn bind(&mut self, cx: &mut Context<Self>) {
        let state = self.state.clone();
        cx.subscribe(&state, |this, _, event: &SpeechEvent, cx| match event {
            SpeechEvent::Started => {
                this.live.clear();
                this.error = None;
                cx.emit(VoiceInputEvent::Started);
                cx.notify();
            }
            SpeechEvent::Partial(text) => {
                this.live = text.to_string();
                cx.emit(VoiceInputEvent::Partial(this.live.clone()));
                cx.notify();
            }
            SpeechEvent::Final(text) => {
                this.live.clear();
                this.error = None;
                let text = text.trim().to_owned();
                if text.is_empty() {
                    let message = "没有识别到语音内容".to_owned();
                    this.error = Some(message.clone());
                    cx.emit(VoiceInputEvent::Error(message));
                } else {
                    cx.emit(VoiceInputEvent::Transcript(text));
                }
                cx.notify();
            }
            SpeechEvent::Cancelled => {
                this.live.clear();
                this.error = None;
                cx.emit(VoiceInputEvent::Cancelled);
                cx.notify();
            }
            SpeechEvent::Error(error) => {
                this.live.clear();
                let message = describe_error(error);
                this.error = Some(message.clone());
                cx.emit(VoiceInputEvent::Error(message));
                cx.notify();
            }
        })
        .detach();
    }

    pub fn set_config(
        &mut self,
        config: VoiceConfig,
        api_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).status().is_active() {
            return;
        }
        self.config = config;
        self.api_key = api_key;
        self.live.clear();
        self.error = None;
        self.state = cx.new(|cx| make_speech_state(&self.config, self.api_key.as_deref(), cx));
        self.bind(cx);
        cx.notify();
    }

    pub fn panel_visible(&self, cx: &App) -> bool {
        self.state.read(cx).status().is_active() || !self.live.is_empty() || self.error.is_some()
    }

    pub fn is_active(&self, cx: &App) -> bool {
        self.state.read(cx).status().is_active()
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.toggle(cx));
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.cancel(cx));
        cx.notify();
    }
}

fn describe_error(error: &SpeechError) -> String {
    match error {
        SpeechError::PermissionDenied => "没有麦克风访问权限".into(),
        SpeechError::NoInputDevice => "没有找到可用的麦克风输入设备".into(),
        SpeechError::Unsupported => {
            #[cfg(target_os = "windows")]
            {
                "Windows 系统听写不可用：请在系统设置中安装对应语言的语音包，并开启“在线语音识别”隐私设置".into()
            }
            #[cfg(not(target_os = "windows"))]
            {
                "当前环境不支持语音输入".into()
            }
        }
        SpeechError::Input(error) => format!("录音失败：{error}"),
        SpeechError::Recognizer(error) => format!("语音识别失败：{error}"),
    }
}

impl Render for VoiceInput {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        SpeechButton::new(&self.state)
            .small()
            .show_when_unsupported(true)
    }
}

/// Recording overlay shown above the input: live transcript lines on top and
/// the microphone waveform below.
#[derive(IntoElement)]
pub struct VoicePanel {
    input: Entity<VoiceInput>,
}

impl VoicePanel {
    pub fn new(input: &Entity<VoiceInput>) -> Self {
        Self {
            input: input.clone(),
        }
    }
}

impl RenderOnce for VoicePanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let this = self.input.read(cx);
        let state = this.state.read(cx);
        let status = state.status();
        let active = status.is_active();
        let live = this.live.clone();
        let error = this.error.clone();
        if !active && live.is_empty() && error.is_none() {
            return div().into_any_element();
        }
        let theme = cx.theme();
        let status_text = match status {
            SpeechStatus::Connecting => "正在连接语音识别…",
            SpeechStatus::Recording if live.is_empty() => "正在聆听…",
            SpeechStatus::Stopping => "正在识别…",
            _ => "",
        };
        let mut panel = v_flex()
            .occlude()
            .w_full()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.alpha(0.32))
            .text_color(theme.foreground);
        if !live.is_empty() {
            panel = panel.child(
                div()
                    .w_full()
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .child(live),
            );
        } else if !status_text.is_empty() {
            panel = panel.child(
                div()
                    .w_full()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(status_text),
            );
        }
        if active {
            panel = panel.child(
                SpeechWaveform::new(&this.state)
                    .w_full()
                    .with_size(gpui_kit::component::Size::Size(px(30.))),
            );
        }
        if let Some(error) = error {
            panel = panel.child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error),
            );
        }
        panel.into_any_element()
    }
}

pub fn voice_panel(input: &Entity<VoiceInput>, cx: &App) -> Option<AnyElement> {
    input
        .read(cx)
        .panel_visible(cx)
        .then(|| VoicePanel::new(input).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{compose_transcript, set_voice_input_value};
    use gpui_kit::AppContext as _;

    #[test]
    fn compose_transcript_preserves_baseline_and_spacing() {
        assert_eq!(compose_transcript("", " 你好 "), "你好");
        assert_eq!(compose_transcript("已有内容", "继续"), "已有内容 继续");
        assert_eq!(compose_transcript("  已有  ", "继续"), "  已有 继续");
        assert_eq!(compose_transcript("已有内容", " "), "已有内容");
    }

    struct EmptyView;

    impl gpui_kit::Render for EmptyView {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div()
        }
    }

    #[test]
    fn voice_input_value_places_cursor_at_end() {
        let mut test_cx = gpui_kit::TestAppContext::single();
        test_cx.update(gpui_kit::init);
        let (_, cx) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|_| EmptyView);
            gpui_kit::component::Root::new(view, window, cx)
        });
        cx.update(|window, cx| {
            let input = cx.new(|cx| gpui_kit::component::input::TextareaState::new(window, cx));
            input.update(cx, |input, cx| {
                set_voice_input_value(input, "你好", window, cx);
                assert_eq!(input.selected_range(), 6..6);
                assert_eq!(input.cursor(), 6);
                set_voice_input_value(input, "你好 世界", window, cx);
                let end = "你好 世界".len();
                assert_eq!(input.selected_range(), end..end);
                assert_eq!(input.cursor(), end);
            });
        });
    }
}
