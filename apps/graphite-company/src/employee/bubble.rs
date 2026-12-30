//! Speech bubble rendering and speech/TTS event pump for the employee scene.

use super::speech::{BubbleStatus, SpeechUpdate};
use super::{EmployeeView, Spot};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, Styled, component::ActiveTheme, div, px,
};
use pg_notify::{Notification, NotificationLevel, NotificationSink as _};
use std::time::Duration;

const BUBBLE_LIFETIME: Duration = Duration::from_secs(8);
const BUBBLE_MAX_CHARS: usize = 240;

impl EmployeeView {
    pub(super) fn selected_employee_id(&self) -> Option<String> {
        self.scene
            .focused()
            .and_then(|index| self.employees.get(index))
            .map(|person| person.id.clone())
    }

    pub(super) fn start_speech_pump(
        &mut self,
        receiver: async_channel::Receiver<SpeechUpdate>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |weak, cx| {
            while let Ok(update) = receiver.recv().await {
                if weak
                    .update(cx, |view, cx| view.apply_speech_update(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn apply_speech_update(&mut self, update: SpeechUpdate, cx: &mut Context<Self>) {
        let SpeechUpdate::Bubble {
            employee_id,
            bubble,
            delta,
        } = update;
        let selected = self.selected_employee_id();
        let is_selected = selected.as_deref() == Some(employee_id.as_str());
        let speak = is_selected && bubble.speak;
        if speak {
            if bubble.status == BubbleStatus::Speaking && bubble.text.is_empty() && delta.is_none()
            {
                self.tts.stop_all();
            }
            if let Some(delta) = delta.as_deref()
                && bubble.status == BubbleStatus::Speaking
            {
                self.tts
                    .push_delta(delta, &self.config.voice, self.voice_api_key.as_deref());
            }
            if matches!(
                bubble.status,
                BubbleStatus::ToolProgress | BubbleStatus::Final
            ) {
                self.tts.finish_turn();
            }
        }
        let seq = bubble.seq;
        let final_msg = bubble.status == BubbleStatus::Final;
        let empty = bubble.text.trim().is_empty();
        if empty {
            self.bubbles.remove(&employee_id);
        } else {
            self.bubbles.insert(employee_id.clone(), bubble);
        }
        if final_msg && !empty {
            let weak = cx.weak_entity();
            let id = employee_id.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(BUBBLE_LIFETIME).await;
                let _ = weak.update(cx, |view, cx| {
                    if view.bubbles.get(&id).is_some_and(|current| {
                        current.seq == seq && current.status == BubbleStatus::Final
                    }) {
                        view.bubbles.remove(&id);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.flush_tts_errors();
        cx.notify();
    }

    pub(super) fn flush_tts_errors(&mut self) {
        for error in self.tts.drain_errors() {
            self.notifications.notify(
                Notification::new("语音播放失败", error)
                    .with_level(NotificationLevel::Warning)
                    .with_tag("company-tts-error"),
            );
        }
    }

    pub(super) fn stop_speech_output(&mut self) {
        self.tts.stop_all();
    }

    pub(super) fn bubble_elements(&self, spots: &[Spot], cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let selected = self.selected_employee_id();
        let mut elements = Vec::new();
        for spot in spots {
            let Some(person) = self.employees.get(spot.index) else {
                continue;
            };
            let Some(bubble) = self.bubbles.get(&person.id) else {
                continue;
            };
            let text = bubble.text.trim();
            if text.is_empty() {
                continue;
            }
            let (bubble_w, anchor_top) = if let Some(frame) = self.cache.get(spot.index) {
                (
                    (spot.side * 1.4).clamp(130., 220.),
                    spot.y + spot.side * frame.top,
                )
            } else {
                (
                    (spot.side * 1.2).clamp(120., 200.),
                    spot.y - spot.side * 0.4,
                )
            };
            let x = spot.x - bubble_w * 0.5;
            let y = (anchor_top - 92.).max(8.);
            let active = selected.as_deref() == Some(person.id.as_str());
            let preview: String = text.chars().take(BUBBLE_MAX_CHARS).collect();
            let status = bubble.status;
            let mut element = div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(bubble_w))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(12.))
                .border_1()
                .border_color(if active {
                    theme.primary.alpha(0.55)
                } else {
                    theme.border
                })
                .bg(theme.background.alpha(0.96))
                .shadow_sm()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(theme.foreground)
                .child(div().line_clamp(4).child(preview));
            if status == BubbleStatus::ToolProgress {
                element = element.child(
                    div()
                        .mt(px(2.))
                        .text_size(px(9.5))
                        .text_color(theme.muted_foreground)
                        .child("执行中…"),
                );
            }
            elements.push(element.into_any_element());
        }
        elements
    }
}
