//! Chat scroll tracking and coalesced streaming repaint scheduling.

use super::super::EmployeeView;
use gpui_kit::Context;

const CHAT_BOTTOM_THRESHOLD_PX: f32 = 48.;

fn chat_gap_from_bottom(max_offset_y: f32, offset_y: f32) -> f32 {
    if max_offset_y <= 0.0 {
        0.0
    } else {
        (max_offset_y + offset_y).max(0.0)
    }
}

fn scroll_delta_y(delta: &gpui_kit::ScrollDelta) -> f32 {
    match delta {
        gpui_kit::ScrollDelta::Pixels(point) => point.y.as_f32(),
        gpui_kit::ScrollDelta::Lines(point) => point.y * 18.0,
        gpui_kit::ScrollDelta::Pages(point) => point.y * 180.0,
    }
}

impl EmployeeView {
    pub(super) fn follow_chat_bottom(&mut self) {
        let gap = chat_gap_from_bottom(
            self.chat.scroll.max_offset().y.as_f32(),
            self.chat.scroll.offset().y.as_f32(),
        );
        if self.chat.follow_bottom || gap <= CHAT_BOTTOM_THRESHOLD_PX {
            self.chat.follow_bottom = true;
            self.chat.scroll.scroll_to_bottom();
        }
    }

    pub(super) fn force_chat_bottom(&mut self) {
        self.chat.follow_bottom = true;
        self.chat.scroll.scroll_to_bottom();
    }

    pub(super) fn on_chat_scroll(&mut self, delta: &gpui_kit::ScrollDelta) -> bool {
        let delta_y = scroll_delta_y(delta);
        let max = self.chat.scroll.max_offset().y.as_f32();
        let offset = self.chat.scroll.offset().y.as_f32() + delta_y;
        let next = chat_gap_from_bottom(max, offset) <= CHAT_BOTTOM_THRESHOLD_PX;
        let changed = self.chat.follow_bottom != next;
        self.chat.follow_bottom = next;
        changed
    }

    /// Coalesce high-frequency streaming deltas into one repaint per ~33ms.
    pub(super) fn schedule_chat_stream_notify(&mut self, cx: &mut Context<Self>) {
        if self.chat.stream_notify_scheduled {
            return;
        }
        let Some(target_id) = self.chat.target.as_ref().map(|target| target.id.clone()) else {
            return;
        };
        self.chat.stream_notify_scheduled = true;
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(33))
                .await;
            let _ = weak.update(cx, |view, cx| {
                view.chat.stream_notify_scheduled = false;
                if view
                    .chat
                    .target
                    .as_ref()
                    .is_none_or(|target| target.id != target_id)
                {
                    return;
                }
                view.follow_chat_bottom();
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::chat_gap_from_bottom;

    #[test]
    fn bottom_gap_tracks_negative_scroll_offsets() {
        assert_eq!(chat_gap_from_bottom(0.0, 0.0), 0.0);
        assert_eq!(chat_gap_from_bottom(200.0, -200.0), 0.0);
        assert_eq!(chat_gap_from_bottom(200.0, -100.0), 100.0);
        assert_eq!(chat_gap_from_bottom(200.0, 0.0), 200.0);
    }
}
