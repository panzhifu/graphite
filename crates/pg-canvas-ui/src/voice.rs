//! Reusable GPUI voice-input button.
//!
//! Hosts embed an `Entity<VoiceInput>`, subscribe to [`VoiceInputEvent`], and
//! insert `Transcript` text into their own focused input. The component owns
//! only recording/transcription state; it never touches document or business
//! data.

use gpui_kit::{
    Context, EventEmitter, IntoElement, ParentElement, Render, Window,
    component::{
        ActiveTheme, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
};
use pg_config::VoiceConfig;
use pg_voice::VoiceSession;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceInputEvent {
    /// Recognized text ready to insert into the caller's input.
    Transcript(String),
    /// Recording or transcription failed; the message is display-ready.
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Recording,
    Transcribing,
}

pub struct VoiceInput {
    config: VoiceConfig,
    api_key: Option<String>,
    session: Option<VoiceSession>,
    phase: Phase,
    error: Option<String>,
}

impl EventEmitter<VoiceInputEvent> for VoiceInput {}

impl VoiceInput {
    pub fn new(config: VoiceConfig, api_key: Option<String>) -> Self {
        Self {
            config,
            api_key,
            session: None,
            phase: Phase::Idle,
            error: None,
        }
    }

    pub fn set_config(&mut self, config: VoiceConfig, api_key: Option<String>) {
        if self.phase == Phase::Idle {
            self.config = config;
            self.api_key = api_key;
            self.error = None;
        }
    }

    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Recording
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Idle => match VoiceSession::start(&self.config, self.api_key.as_deref()) {
                Ok(session) => {
                    self.session = Some(session);
                    self.phase = Phase::Recording;
                    self.error = None;
                    cx.notify();
                }
                Err(error) => self.fail(error.to_string(), cx),
            },
            Phase::Recording => {
                let Some(session) = self.session.take() else {
                    self.phase = Phase::Idle;
                    cx.notify();
                    return;
                };
                self.phase = Phase::Transcribing;
                cx.notify();
                cx.spawn(async move |weak, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { session.stop() })
                        .await;
                    let _ = weak.update(cx, |this, cx| {
                        this.phase = Phase::Idle;
                        match result {
                            Ok(text) => {
                                this.error = None;
                                cx.emit(VoiceInputEvent::Transcript(text));
                                cx.notify();
                            }
                            Err(error) => this.fail(error.to_string(), cx),
                        }
                    });
                })
                .detach();
            }
            Phase::Transcribing => {}
        }
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.phase = Phase::Idle;
        self.error = Some(message.clone());
        cx.emit(VoiceInputEvent::Error(message));
        cx.notify();
    }
}

impl Render for VoiceInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, primary) = match self.phase {
            Phase::Idle => (
                if self.config.provider == "cloud" {
                    "语音输入（云端）"
                } else {
                    "语音输入"
                },
                false,
            ),
            Phase::Recording => ("停止录音", true),
            Phase::Transcribing => ("识别中…", false),
        };
        let mut button = Button::new("voice-input")
            .small()
            .label(label)
            .disabled(self.phase == Phase::Transcribing)
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        if primary {
            button = button.primary();
        }
        div()
            .when_some(self.error.clone(), |view, error| {
                view.child(div().text_xs().text_color(cx.theme().danger).child(error))
            })
            .child(button)
    }
}
