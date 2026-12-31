//! Speech bubble rendering and speech/TTS event pump for the employee scene.

use super::speech::{BubbleStatus, SpeechUpdate};
use super::{EmployeeView, Spot};
use gpui_kit::{
    AnyElement, App, Context, ElementId, IntoElement, ParentElement, SharedString, Styled,
    component::{ActiveTheme, text::TextView},
    div, px,
};
use pg_notify::{Notification, NotificationLevel, NotificationSink as _};
use std::time::Duration;

const BUBBLE_LIFETIME: Duration = Duration::from_secs(8);
const BUBBLE_PREVIEW_CHARS: usize = 80;
const BUBBLE_TOOL_CHARS: usize = 48;

fn is_sentence_boundary(chars: &[char], index: usize) -> bool {
    match chars[index] {
        '。' | '！' | '？' | '!' | '?' | ';' | '；' | '\n' => true,
        '.' => chars.get(index + 1).is_none_or(|next| next.is_whitespace()),
        _ => false,
    }
}

fn tail_preview(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= BUBBLE_PREVIEW_CHARS {
        return text.to_owned();
    }
    let start_min = chars.len() - BUBBLE_PREVIEW_CHARS;
    if let Some(start) = (start_min..chars.len()).find(|&index| is_sentence_boundary(&chars, index))
    {
        let candidate: String = chars[start + 1..].iter().collect();
        let candidate = candidate.trim();
        if !candidate.is_empty() {
            return format!("…{candidate}");
        }
    }
    let tail: String = chars[start_min..].iter().collect();
    format!("…{}", tail.trim())
}

fn bubble_preview(text: &str, status: BubbleStatus) -> String {
    let text = text.trim();
    if status == BubbleStatus::ToolProgress {
        let mut preview: String = text.chars().take(BUBBLE_TOOL_CHARS).collect();
        if text.chars().count() > BUBBLE_TOOL_CHARS {
            preview.push('…');
        }
        return preview;
    }
    tail_preview(text)
}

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
            let status = bubble.status;
            let preview = bubble_preview(text, status);
            let anchor_top = self
                .cache
                .get(spot.index)
                .map_or(spot.y - spot.side * 0.4, |frame| {
                    spot.y + spot.side * frame.top
                });
            let longest_line = preview
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0) as f32;
            let bubble_w = (longest_line * 7.2 + 26.).clamp(96., 220.);
            let x = spot.x - bubble_w * 0.5;
            let chars = preview.chars().count() as f32;
            let lines = ((chars * 7.2) / (bubble_w - 20.)).ceil().clamp(1., 4.);
            let extra = if status == BubbleStatus::ToolProgress {
                16.
            } else {
                14.
            };
            let bubble_h = (lines * 16. + extra).clamp(30., 78.);
            let y = (anchor_top - bubble_h - 10.).max(8.);
            let active = selected.as_deref() == Some(person.id.as_str());
            let border = if active {
                theme.primary.alpha(0.55)
            } else {
                theme.border
            };
            let mut element = div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(bubble_w))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(13.))
                .border_1()
                .border_color(border)
                .bg(theme.background.alpha(0.97))
                .shadow_sm()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(theme.foreground);
            if status == BubbleStatus::ToolProgress {
                element = element.child(div().line_clamp(3).child(preview));
                element = element.child(
                    div()
                        .mt(px(2.))
                        .text_size(px(9.5))
                        .text_color(theme.muted_foreground)
                        .child("执行中…"),
                );
            } else {
                element = element.child(
                    div().w_full().max_h(px(82.)).overflow_hidden().child(
                        TextView::markdown(
                            ElementId::Name(format!("employee-bubble-{}", person.id).into()),
                            SharedString::from(preview),
                        )
                        .selectable(false)
                        .scrollable(false)
                        .w_full()
                        .text_size(px(11.5))
                        .text_color(theme.foreground),
                    ),
                );
            }
            elements.push(element.into_any_element());
        }
        elements
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_bubble_text_keeps_markdown_untouched() {
        assert_eq!(
            bubble_preview("**已完成** 任务查看。", BubbleStatus::Final),
            "**已完成** 任务查看。"
        );
    }

    #[test]
    fn long_bubble_text_keeps_tail_sentence_and_ellipsis() {
        let text = format!("第一句话。{}最后一句话。", "中间内容".repeat(40));
        let preview = bubble_preview(&text, BubbleStatus::Speaking);
        assert!(preview.starts_with('…'));
        assert!(preview.contains("最后一句话。"));
        assert!(preview.chars().count() <= BUBBLE_PREVIEW_CHARS + 2);
    }

    #[test]
    fn tool_progress_is_capped() {
        let text = "正在处理".repeat(40);
        let preview = bubble_preview(&text, BubbleStatus::ToolProgress);
        assert!(preview.chars().count() <= BUBBLE_TOOL_CHARS + 1);
        assert!(preview.ends_with('…'));
    }
}
