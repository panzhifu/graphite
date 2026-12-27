//! Employee chat panel frame and composer rendering.

use super::super::{EmployeeView, HistoryNext, HistoryPrevious};
use super::approval::{Role, truncate_chars};
use super::images;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Textarea,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::{scroll::floating_scrollbar, voice::voice_panel};

impl EmployeeView {
    pub(crate) fn chat_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.chat.target.as_ref()?;
        let scroll = self.chat_messages(target, cx);
        let theme = cx.theme();
        let unread = self.unread_count(&target.id);
        let scroll_area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("employee-chat-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.chat.scroll)
                    .child(scroll),
            )
            .child(floating_scrollbar(&self.chat.scroll, cx));
        let thinking = self.chat.streaming
            && self.chat.messages.last().is_some_and(|message| {
                message.role == Role::Assistant
                    && message.text.trim().is_empty()
                    && !message.reasoning.trim().is_empty()
            });
        let mut panel = v_flex()
            .id("employee-chat-panel")
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .shadow_sm()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("与 {} 对话", target.name)),
                    )
                    .child(
                        Button::new("chat-messages")
                            .small()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(div().child("消息"))
                                    .when(unread > 0, |row| {
                                        row.child(
                                            div()
                                                .min_w(px(16.))
                                                .h(px(16.))
                                                .px(px(4.))
                                                .rounded(px(8.))
                                                .bg(theme.danger)
                                                .text_color(theme.primary_foreground)
                                                .text_size(px(10.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(if unread > 9 {
                                                    "9+".to_owned()
                                                } else {
                                                    unread.to_string()
                                                }),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_chat_messages(cx))),
                    )
                    .when(self.chat.streaming, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.primary)
                                .child(if thinking {
                                    "思考中…"
                                } else {
                                    "回复中…"
                                }),
                        )
                    })
                    .when(!self.chat.streaming, |row| {
                        row.child(
                            Button::new("chat-new-session")
                                .small()
                                .label("新会话")
                                .on_click(cx.listener(|view, _, _, cx| view.new_chat_session(cx))),
                        )
                    }),
            )
            .child(scroll_area);
        if let Some(notice) = &self.chat.notice {
            panel = panel.child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .items_start()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.warning.alpha(0.08))
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(13.))
                            .text_color(theme.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(notice.clone()),
                    ),
            );
        }
        if let Some(error) = &self.chat.error {
            panel = panel.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.danger)
                    .border_t_1()
                    .border_color(theme.border)
                    .child(error.clone()),
            );
        }
        if let Some(approval) = &self.chat.approval {
            panel = panel.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.warning.alpha(0.08))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.warning)
                            .child(match approval.agent.as_deref() {
                                Some(agent) => format!("需要确认 · {agent} · {}", approval.tool),
                                None => format!("需要确认 · {}", approval.tool),
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(truncate_chars(&approval.arguments, 200)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("chat-approve")
                                    .primary()
                                    .small()
                                    .label("允许")
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.resolve_chat_approval(true, cx)
                                    })),
                            )
                            .child(Button::new("chat-deny").small().label("拒绝").on_click(
                                cx.listener(|view, _, _, cx| view.resolve_chat_approval(false, cx)),
                            )),
                    ),
            );
        }
        if let Some(overlay) = self.chat_message_panel(cx) {
            panel = panel.child(overlay);
        }
        Some(panel.into_any_element())
    }

    pub(crate) fn chat_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.chat.input.clone()?;
        let voice = self.chat.voice.clone()?;
        let theme = cx.theme();
        let weak = cx.weak_entity();
        let mut row = h_flex()
            .id("employee-chat-composer")
            .key_context("EmployeeChat")
            .on_action(cx.listener(|view, _: &HistoryPrevious, window, cx| {
                view.chat_history_previous(window, cx)
            }))
            .on_action(
                cx.listener(|view, _: &HistoryNext, window, cx| view.chat_history_next(window, cx)),
            )
            .occlude()
            .w_full()
            .gap_2()
            .items_end()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .child(div().flex_1().min_w_0().child(
                Textarea::new(&input).appearance(false).w_full().on_paste(
                    move |item, _window, cx| {
                        let images = images::images_from_clipboard(item);
                        if images.is_empty() {
                            return false;
                        }
                        let _ = weak.update(cx, |view, cx| {
                            view.add_chat_images(images, cx);
                        });
                        true
                    },
                ),
            ))
            .child(voice.clone());
        if self.chat.streaming {
            row = row.child(
                Button::new("chat-cancel")
                    .small()
                    .icon(IconName::Square)
                    .tooltip("取消")
                    .on_click(cx.listener(|view, _, _, cx| view.cancel_chat(cx))),
            );
        } else {
            row = row.child(
                Button::new("chat-send")
                    .primary()
                    .small()
                    .icon(IconName::ArrowUp)
                    .tooltip("发送")
                    .on_click(cx.listener(|view, _, window, cx| view.send_chat(window, cx))),
            );
        }
        let mut column = v_flex().w_full().gap_2();
        if let Some(panel) = voice_panel(&voice, cx) {
            column = column.child(panel);
        }
        if let Some(strip) = self.chat_attachment_strip(cx) {
            column = column.child(strip);
        }
        column = column.child(row);
        let snapshot = if self.chat.streaming {
            None
        } else {
            self.context_meter_snapshot()
        };
        let Some(snapshot) = snapshot else {
            return Some(column.into_any_element());
        };
        let status = self.context_meter_status(&snapshot, cx);
        let panel = self
            .chat
            .context_open
            .then(|| self.context_meter_panel(&snapshot, cx));
        let mut stack = v_flex()
            .relative()
            .w_full()
            .gap_1()
            .on_key_down(cx.listener(|view, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && view.chat.context_open {
                    view.chat.context_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(column)
            .child(status);
        if let Some(panel) = panel {
            stack = stack.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .bottom(px(32.))
                    .w_full()
                    .child(panel),
            );
        }
        Some(stack.into_any_element())
    }
}
