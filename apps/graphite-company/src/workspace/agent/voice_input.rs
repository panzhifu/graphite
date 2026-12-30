//! Voice-input event handling for the workspace agent panel.

use super::super::Workspace;
use gpui_kit::{Context, Focusable as _, Window};
use pg_canvas_ui::voice::{VoiceInputEvent, compose_transcript, set_voice_input_value};

pub(super) fn handle(
    workspace: &mut Workspace,
    event: &VoiceInputEvent,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(panel) = &mut workspace.agent else {
        return;
    };
    match event {
        VoiceInputEvent::Started => {
            panel.voice_base = Some(panel.input.read(cx).value().to_string());
        }
        VoiceInputEvent::Partial(text) => {
            let base = panel.voice_base.clone().unwrap_or_default();
            let next = compose_transcript(&base, text);
            panel.input.update(cx, |input, cx| {
                set_voice_input_value(input, next, window, cx)
            });
        }
        VoiceInputEvent::Transcript(text) => {
            let base = panel
                .voice_base
                .take()
                .unwrap_or_else(|| panel.input.read(cx).value().to_string());
            let next = compose_transcript(&base, text);
            panel.input.update(cx, |input, cx| {
                set_voice_input_value(input, next, window, cx)
            });
            panel.input.focus_handle(cx).focus(window, cx);
        }
        VoiceInputEvent::Cancelled => {
            if let Some(base) = panel.voice_base.take() {
                panel.input.update(cx, |input, cx| {
                    set_voice_input_value(input, base, window, cx)
                });
            }
        }
        VoiceInputEvent::Error(error) => {
            if let Some(base) = panel.voice_base.take() {
                panel.input.update(cx, |input, cx| {
                    set_voice_input_value(input, base, window, cx)
                });
            }
            panel.lines.push(format!("语音输入失败 · {error}"));
        }
    }
    cx.notify();
}
