//! Shared per-employee speech bubble state for direct and background turns.

use async_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BubbleStatus {
    Speaking,
    ToolProgress,
    Final,
}

#[derive(Clone, Debug)]
pub(crate) struct Bubble {
    pub text: String,
    pub status: BubbleStatus,
    pub seq: u64,
    pub updated_at: Instant,
    /// Whether the selected employee's reply for this turn should be spoken.
    pub speak: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum SpeechUpdate {
    Bubble {
        employee_id: String,
        bubble: Bubble,
        delta: Option<String>,
    },
}

struct Inner {
    bubbles: HashMap<String, Bubble>,
    next_seq: u64,
}

#[derive(Clone)]
pub(crate) struct SpeechHub {
    inner: Arc<Mutex<Inner>>,
    tx: Sender<SpeechUpdate>,
}

impl SpeechHub {
    pub(crate) fn new() -> (Self, Receiver<SpeechUpdate>) {
        let (tx, rx) = async_channel::unbounded();
        (
            Self {
                inner: Arc::new(Mutex::new(Inner {
                    bubbles: HashMap::new(),
                    next_seq: 0,
                })),
                tx,
            },
            rx,
        )
    }

    fn update(&self, employee_id: &str, mutate: impl FnOnce(&mut Bubble)) -> Bubble {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.next_seq = inner.next_seq.wrapping_add(1);
        let seq = inner.next_seq;
        let bubble = inner
            .bubbles
            .entry(employee_id.to_owned())
            .or_insert_with(|| Bubble {
                text: String::new(),
                status: BubbleStatus::Speaking,
                seq,
                updated_at: Instant::now(),
                speak: false,
            });
        bubble.seq = seq;
        bubble.updated_at = Instant::now();
        mutate(bubble);
        bubble.clone()
    }

    fn send(&self, employee_id: &str, bubble: Bubble, delta: Option<String>) {
        let _ = self.tx.try_send(SpeechUpdate::Bubble {
            employee_id: employee_id.to_owned(),
            bubble,
            delta,
        });
    }

    pub(crate) fn begin_turn(&self, employee_id: &str, speak: bool) {
        let bubble = self.update(employee_id, |bubble| {
            bubble.text.clear();
            bubble.status = BubbleStatus::Speaking;
            bubble.speak = speak;
        });
        self.send(employee_id, bubble, None);
    }

    pub(crate) fn set_speak(&self, employee_id: &str, speak: bool) {
        let bubble = {
            let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            let Some(bubble) = inner.bubbles.get_mut(employee_id) else {
                return;
            };
            if bubble.speak == speak {
                return;
            }
            bubble.speak = speak;
            bubble.clone()
        };
        self.send(employee_id, bubble, None);
    }

    pub(crate) fn text_delta(&self, employee_id: &str, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let bubble = self.update(employee_id, |bubble| {
            if bubble.status != BubbleStatus::Speaking {
                bubble.text.clear();
            }
            bubble.status = BubbleStatus::Speaking;
            bubble.text.push_str(delta);
        });
        self.send(employee_id, bubble, Some(delta.to_owned()));
    }

    pub(crate) fn tool_status(&self, employee_id: &str, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let bubble = self.update(employee_id, |bubble| {
            bubble.text = text.to_owned();
            bubble.status = BubbleStatus::ToolProgress;
        });
        self.send(employee_id, bubble, None);
    }

    pub(crate) fn finish_turn(&self, employee_id: &str, final_text: &str) {
        let bubble = self.update(employee_id, |bubble| {
            let final_text = final_text.trim();
            if !final_text.is_empty() {
                bubble.text = final_text.to_owned();
            }
            bubble.status = BubbleStatus::Final;
        });
        self.send(employee_id, bubble, None);
    }

    pub(crate) fn fail_turn(&self, employee_id: &str) {
        let bubble = self.update(employee_id, |bubble| {
            bubble.status = BubbleStatus::Final;
        });
        self.send(employee_id, bubble, None);
    }

    #[cfg(test)]
    pub(crate) fn bubble(&self, employee_id: &str) -> Option<Bubble> {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .bubbles
            .get(employee_id)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_deltas_update_bubble_and_emit_delta_events() {
        let (hub, rx) = SpeechHub::new();
        hub.begin_turn("GH-0001", true);
        let _ = rx.try_recv();
        hub.text_delta("GH-0001", "你好");
        hub.text_delta("GH-0001", "世界");
        let first = rx.try_recv().unwrap();
        let SpeechUpdate::Bubble { delta, .. } = first;
        assert_eq!(delta.as_deref(), Some("你好"));
        let bubble = hub.bubble("GH-0001").unwrap();
        assert_eq!(bubble.text, "你好世界");
        assert_eq!(bubble.status, BubbleStatus::Speaking);
    }

    #[test]
    fn tool_status_replaces_text_and_next_delta_starts_new_segment() {
        let (hub, rx) = SpeechHub::new();
        hub.begin_turn("GH-0001", true);
        hub.text_delta("GH-0001", "先检查");
        hub.tool_status("GH-0001", "正在读取文件");
        let bubble = hub.bubble("GH-0001").unwrap();
        assert_eq!(bubble.text, "正在读取文件");
        assert_eq!(bubble.status, BubbleStatus::ToolProgress);
        hub.text_delta("GH-0001", "已完成");
        let bubble = hub.bubble("GH-0001").unwrap();
        assert_eq!(bubble.text, "已完成");
        assert_eq!(bubble.status, BubbleStatus::Speaking);
        let _ = rx;
    }

    #[test]
    fn speak_flag_isolated_per_turn() {
        let (hub, _rx) = SpeechHub::new();
        hub.begin_turn("GH-0001", true);
        hub.text_delta("GH-0001", "语音回复");
        assert!(hub.bubble("GH-0001").unwrap().speak);
        hub.finish_turn("GH-0001", "语音回复");
        assert!(hub.bubble("GH-0001").unwrap().speak);
        hub.begin_turn("GH-0001", false);
        hub.text_delta("GH-0001", "文字回复");
        assert!(!hub.bubble("GH-0001").unwrap().speak);
    }

    #[test]
    fn finish_marks_final_and_keeps_final_text() {
        let (hub, _rx) = SpeechHub::new();
        hub.begin_turn("GH-0001", true);
        hub.text_delta("GH-0001", "部分");
        hub.finish_turn("GH-0001", "最终回复");
        let bubble = hub.bubble("GH-0001").unwrap();
        assert_eq!(bubble.text, "最终回复");
        assert_eq!(bubble.status, BubbleStatus::Final);
    }
}
