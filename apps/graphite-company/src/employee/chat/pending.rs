//! Queued user input for the employee chat: accept messages while a turn is
//! running, show what is still waiting, and start the next turn once the agent
//! is idle.

use super::super::EmployeeView;
use super::approval::{ChatMessage, Role};
use super::images::ChatImage;
use gpui_kit::{
    AnyElement, Context, FontWeight,
    component::{ActiveTheme, Sizable as _, button::Button, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_agent_core::{InputId, UserInput};
use std::collections::HashSet;

impl EmployeeView {
    /// Queues a message that arrives while a turn is in flight. The agent loop
    /// injects it at its next step boundary; the bubble appears only when that
    /// happens.
    pub(super) fn queue_chat_message(
        &mut self,
        text: String,
        attachments: Vec<ChatImage>,
        cx: &mut Context<Self>,
    ) {
        let text = if text.is_empty() {
            "请查看这些图片。".to_owned()
        } else {
            text
        };
        let images = attachments
            .iter()
            .map(|image| image.model.clone())
            .collect();
        let id = self.chat.pending.push(UserInput { text, images });
        if !attachments.is_empty() {
            self.chat.pending_images.insert(id, attachments);
        }
        cx.notify();
    }

    /// Moves still-queued messages back into the composer after a cancel so
    /// nothing typed during the run is lost; queued text precedes any draft.
    pub(super) fn restore_chat_pending_to_input(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let queued = self.chat.pending.snapshot();
        let mut texts = Vec::new();
        for (id, input) in queued {
            self.chat.pending.cancel(id);
            if let Some(images) = self.chat.pending_images.remove(&id) {
                self.chat.attachments.extend(images);
            }
            texts.push(input.text);
        }
        if texts.is_empty() {
            self.prune_pending_previews();
            return;
        }
        if let Some(input) = self.chat.input.clone() {
            let current = input.read(cx).value().trim().to_owned();
            let mut combined = texts.join("\n\n");
            if !current.is_empty() {
                combined.push_str("\n\n");
                combined.push_str(&current);
            }
            input.update(cx, |input, cx| input.set_value(combined, window, cx));
        }
        self.prune_pending_previews();
        cx.notify();
    }

    pub(super) fn remove_chat_pending(&mut self, id: InputId, cx: &mut Context<Self>) {
        if self.chat.pending.cancel(id) {
            self.chat.pending_images.remove(&id);
            cx.notify();
        }
    }

    /// Starts the next turn from the oldest queued message. The idle composer
    /// Enter and the strip's send button both come through here.
    pub(super) fn dispatch_chat_pending(&mut self, cx: &mut Context<Self>) {
        if self.chat.streaming {
            return;
        }
        let Some((id, input)) = self.chat.pending.take_front() else {
            return;
        };
        let images = self.chat.pending_images.remove(&id).unwrap_or_default();
        self.begin_chat_turn(input.text, images, cx);
    }

    /// Keeps a queued message moving after a turn completed: it becomes the
    /// next turn instead of waiting for another Enter.
    pub(super) fn continue_chat_pending(
        &mut self,
        result: &pg_agent_core::AgentResult<pg_agent_core::TurnEndReason>,
        cx: &mut Context<Self>,
    ) {
        if self.chat.streaming {
            return;
        }
        let Some((id, input)) = self.chat.pending.next_turn_after(result) else {
            return;
        };
        let images = self.chat.pending_images.remove(&id).unwrap_or_default();
        self.begin_chat_turn(input.text, images, cx);
    }

    /// Drops previews of queued entries that already left the queue so images
    /// of a cancelled or injected message do not outlive it.
    pub(super) fn prune_pending_previews(&mut self) {
        let queued: HashSet<InputId> = self
            .chat
            .pending
            .snapshot()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        self.chat.pending_images.retain(|id, _| queued.contains(id));
    }

    /// A queued message joined the running turn: it becomes part of the
    /// transcript, followed by a fresh assistant message for the next deltas.
    pub(super) fn apply_pending_injected(
        &mut self,
        id: InputId,
        input: UserInput,
        cx: &mut Context<Self>,
    ) {
        if self.chat.cancel.is_cancelled() {
            return;
        }
        let images = self.chat.pending_images.remove(&id).unwrap_or_default();
        self.chat.messages.push(ChatMessage {
            role: Role::User,
            text: input.text,
            reasoning: String::new(),
            images,
            peer_from: None,
            tools: Vec::new(),
        });
        self.chat.messages.push(ChatMessage {
            role: Role::Assistant,
            text: String::new(),
            reasoning: String::new(),
            images: Vec::new(),
            peer_from: None,
            tools: Vec::new(),
        });
        self.chat.scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn apply_tool_progress(
        &mut self,
        name: String,
        progress: String,
        cx: &mut Context<Self>,
    ) {
        if self.chat.cancel.is_cancelled() {
            return;
        }
        let message = super::approval::assistant_message_mut(&mut self.chat.messages);
        super::approval::record_tool_progress(message, &name, progress);
        cx.notify();
    }

    pub(super) fn chat_pending_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.chat.pending.snapshot();
        if pending.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let streaming = self.chat.streaming;
        let mut strip = v_flex()
            .w_full()
            .gap_1()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.alpha(0.18))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(if streaming {
                                "待发送 · 当前步骤结束后送达"
                            } else {
                                "待发送"
                            }),
                    )
                    .when(!streaming, |row| {
                        row.child(
                            Button::new("chat-pending-send")
                                .small()
                                .label("发送")
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.dispatch_chat_pending(cx)),
                                ),
                        )
                    }),
            );
        for (index, (id, input)) in pending.into_iter().enumerate() {
            let images = self
                .chat
                .pending_images
                .get(&id)
                .map_or(0, |images| images.len());
            strip = strip.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .child(input.text),
                    )
                    .when(images > 0, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(format!("{images} 图")),
                        )
                    })
                    .child(
                        div()
                            .id(("chat-pending-remove", index))
                            .flex_shrink_0()
                            .size(px(18.))
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("×")
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.remove_chat_pending(id, cx)),
                            ),
                    ),
            );
        }
        Some(strip.into_any_element())
    }
}
