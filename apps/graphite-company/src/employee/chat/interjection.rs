//! Mid-turn interjections for the employee chat: send while a turn is running,
//! show them as pending bubbles, deliver them at the next step boundary, and
//! restore unsent text when the turn is cancelled.

use super::super::EmployeeView;
use super::PendingInterjection;
use super::approval::{ChatMessage, Role};
use super::images::ChatImage;
use pg_agent_core::{Interjection, InterjectionId};

impl super::ChatState {
    pub(super) fn queue_interjection(&mut self, text: String, attachments: Vec<ChatImage>) {
        let text = if text.is_empty() {
            "请查看这些图片。".to_owned()
        } else {
            text
        };
        let images = attachments
            .iter()
            .map(|image| image.model.clone())
            .collect();
        let id = self.interjections.push(Interjection {
            text: text.clone(),
            images,
        });
        self.messages.push(ChatMessage {
            role: Role::User,
            text: text.clone(),
            reasoning: String::new(),
            images: attachments.clone(),
            peer_from: None,
            tools: Vec::new(),
            skills: Vec::new(),
            at: super::approval::now_secs(),
            pending: true,
        });
        self.pending_interjections
            .push(PendingInterjection { id, attachments });
    }

    pub(super) fn drain_unsent_interjections(&mut self) -> Option<(Vec<String>, Vec<ChatImage>)> {
        let drained = self.interjections.drain();
        self.messages
            .retain(|message| !(message.role == Role::User && message.pending));
        if drained.is_empty() {
            self.pending_interjections.clear();
            return None;
        }
        let mut texts = Vec::with_capacity(drained.len());
        let mut attachments = Vec::new();
        for (id, input) in drained {
            if let Some(index) = self
                .pending_interjections
                .iter()
                .position(|pending| pending.id == id)
            {
                let pending = self.pending_interjections.remove(index);
                attachments.extend(pending.attachments);
            }
            texts.push(input.text);
        }
        self.pending_interjections.clear();
        Some((texts, attachments))
    }

    /// Returns whether at least one interjection joined the transcript.
    pub(super) fn apply_interjections_delivered(
        &mut self,
        items: Vec<(InterjectionId, Interjection)>,
    ) -> bool {
        if items.is_empty() {
            return false;
        }
        for (id, input) in items {
            let attachments = self
                .pending_interjections
                .iter()
                .position(|pending| pending.id == id)
                .map(|index| self.pending_interjections.remove(index).attachments);
            if let Some(message) = self.messages.iter_mut().find(|message| {
                message.pending && message.role == Role::User && message.text == input.text
            }) {
                message.pending = false;
                if let Some(attachments) = attachments {
                    message.images = attachments;
                }
            } else {
                let images = attachments.unwrap_or_default();
                self.messages.push(ChatMessage {
                    role: Role::User,
                    text: input.text,
                    reasoning: String::new(),
                    images,
                    peer_from: None,
                    tools: Vec::new(),
                    skills: Vec::new(),
                    at: super::approval::now_secs(),
                    pending: false,
                });
            }
        }
        self.messages.push(ChatMessage {
            role: Role::Assistant,
            text: String::new(),
            reasoning: String::new(),
            images: Vec::new(),
            peer_from: None,
            tools: Vec::new(),
            skills: Vec::new(),
            at: super::approval::now_secs(),
            pending: false,
        });
        true
    }
}

impl EmployeeView {
    pub(super) fn send_interjection(
        &mut self,
        text: String,
        attachments: Vec<ChatImage>,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.chat.queue_interjection(text, attachments);
        self.follow_chat_bottom();
        cx.notify();
    }

    /// Moves interjections that never reached a step boundary back into the
    /// composer after cancellation; interjection text precedes any draft.
    pub(super) fn restore_unsent_interjections(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some((texts, attachments)) = self.chat.drain_unsent_interjections() else {
            return;
        };
        self.chat.attachments.extend(attachments);
        if let Some(input) = self.chat.input.clone() {
            let current = input.read(cx).value().trim().to_owned();
            let mut combined = texts.join("\n\n");
            if !current.is_empty() {
                combined.push_str("\n\n");
                combined.push_str(&current);
            }
            input.update(cx, |input, cx| input.set_value(combined, window, cx));
        }
        cx.notify();
    }

    pub(super) fn drain_unsent_interjections(&mut self) -> Option<(Vec<String>, Vec<ChatImage>)> {
        self.chat.drain_unsent_interjections()
    }

    /// A delivered batch joins the transcript in order and gets one assistant
    /// placeholder for the continuation.
    pub(super) fn apply_interjections_delivered(
        &mut self,
        items: Vec<(InterjectionId, Interjection)>,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.chat.cancel.is_cancelled() {
            return;
        }
        if self.chat.apply_interjections_delivered(items) {
            self.follow_chat_bottom();
            cx.notify();
        }
    }

    pub(super) fn apply_tool_progress(
        &mut self,
        name: String,
        progress: String,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.chat.cancel.is_cancelled() {
            return;
        }
        let message = super::approval::assistant_message_mut(&mut self.chat.messages);
        super::approval::record_tool_progress(message, &name, progress);
        self.schedule_chat_stream_notify(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::employee::chat::ChatState;
    use pg_agent_core::Interjection;

    #[test]
    fn unsent_interjections_restore_in_send_order() {
        let mut chat = ChatState::default();
        chat.queue_interjection("第一条".into(), Vec::new());
        chat.queue_interjection("第二条".into(), Vec::new());
        assert_eq!(chat.pending_interjections.len(), 2);
        assert_eq!(chat.messages.len(), 2);
        assert!(chat.messages.iter().all(|message| message.pending));

        let (texts, attachments) = chat.drain_unsent_interjections().unwrap();
        assert_eq!(texts, vec!["第一条".to_owned(), "第二条".to_owned()]);
        assert!(attachments.is_empty());
        assert!(chat.pending_interjections.is_empty());
        assert!(chat.interjections.is_empty());
        assert!(chat.messages.is_empty());
    }

    #[test]
    fn delivered_batch_builds_users_and_one_assistant_placeholder() {
        let mut chat = ChatState::default();
        chat.queue_interjection("先回答这个".into(), Vec::new());
        chat.queue_interjection("继续原任务".into(), Vec::new());
        let ids: Vec<_> = chat
            .pending_interjections
            .iter()
            .map(|pending| pending.id)
            .collect();
        let items = vec![
            (ids[0], Interjection::text("先回答这个")),
            (ids[1], Interjection::text("继续原任务")),
        ];
        assert!(chat.apply_interjections_delivered(items));
        assert!(chat.pending_interjections.is_empty());
        assert!(chat.messages.iter().all(|message| !message.pending));
        let roles: Vec<_> = chat.messages.iter().map(|message| message.role).collect();
        assert_eq!(roles, vec![Role::User, Role::User, Role::Assistant]);
        let texts: Vec<_> = chat
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .map(|message| message.text.as_str())
            .collect();
        assert_eq!(texts, vec!["先回答这个", "继续原任务"]);
    }
}
