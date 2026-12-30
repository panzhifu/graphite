//! Unified message timeline rendering for the employee chat panel.

use super::super::EmployeeView;
use super::approval::{ChatTarget, ToolCallStatus};
use super::timeline::{TimelineRole, build_timeline};
use gpui_kit::{
    Context, FontWeight, IntoElement, ObjectFit, ParentElement, Styled, StyledImage,
    component::{ActiveTheme, Sizable as _, button::Button, h_flex, text::TextView, v_flex},
    div, img,
    prelude::*,
    px, relative,
};

impl EmployeeView {
    pub(super) fn chat_messages(
        &self,
        target: &ChatTarget,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let roster: std::collections::HashMap<String, String> = self
            .employees
            .iter()
            .map(|employee| {
                let display = if employee.display_number.is_empty() {
                    employee.id.as_str()
                } else {
                    employee.display_number.as_str()
                };
                (
                    employee.id.clone(),
                    format!("{}（{display}）", employee.name),
                )
            })
            .collect();
        let entries = build_timeline(
            &self.chat.messages,
            &self.chat.message_entries,
            &target.id,
            &target.name,
            &roster,
            self.chat.streaming,
        );
        let mut scroll = v_flex().w_full().p_3().pb_4();
        if entries.is_empty() {
            scroll = scroll.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("向「{}」发送消息开始对话。", target.name)),
            );
        }
        for (index, entry) in entries.iter().enumerate() {
            if entry.role == TimelineRole::Operator {
                scroll = scroll.child(
                    h_flex().w_full().justify_end().mb_3().child(
                        v_flex()
                            .max_w(relative(0.86))
                            .items_end()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.primary)
                                    .child(entry.sender_name.clone()),
                            )
                            .when(!entry.images.is_empty(), |column| {
                                let mut images = h_flex().flex_wrap().justify_end().gap_2();
                                for image in &entry.images {
                                    images = images.child(
                                        img(image.preview.clone())
                                            .max_w(px(150.))
                                            .max_h(px(150.))
                                            .rounded(px(10.))
                                            .object_fit(ObjectFit::Cover),
                                    );
                                }
                                column.child(images)
                            })
                            .when(!entry.text.is_empty(), |column| {
                                column.child(
                                    div()
                                        .min_w_0()
                                        .rounded(px(14.))
                                        .bg(theme.primary.alpha(0.14))
                                        .border_1()
                                        .border_color(theme.primary.alpha(0.28))
                                        .px_3()
                                        .py_2()
                                        .text_size(px(13.))
                                        .text_color(theme.foreground)
                                        .child(entry.text.clone()),
                                )
                            }),
                    ),
                );
                continue;
            }
            let has_tools = !entry.tools.is_empty();
            let running_tool = entry
                .tools
                .iter()
                .any(|tool| tool.status == ToolCallStatus::Running);
            let thinking = entry.streaming
                && entry.text.trim().is_empty()
                && !entry.reasoning.trim().is_empty()
                && !has_tools;
            let mut content = v_flex().min_w_0().gap_2();
            if has_tools {
                content = content.child(self.chat_tool_process(index, &entry.tools, cx));
            }
            if thinking {
                content = content.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child("思考中…"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.muted_foreground)
                                .child(entry.reasoning.clone()),
                        ),
                );
            } else if !entry.text.is_empty() {
                content = content.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(13.))
                        .text_color(theme.foreground)
                        .child(
                            TextView::markdown(
                                gpui_kit::ElementId::named_usize("employee-chat-md", index),
                                entry.text.clone(),
                            )
                            .selectable(true)
                            .scrollable(false)
                            .w_full()
                            .text_size(px(13.))
                            .text_color(theme.foreground),
                        ),
                );
            } else if entry.streaming && !has_tools {
                content = content.child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme.muted_foreground)
                        .child("正在回复…"),
                );
            } else if !entry.streaming && !has_tools && !running_tool {
                content = content.child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme.muted_foreground)
                        .child("（没有回复内容）"),
                );
            }
            let mut header_text = entry.sender_name.clone();
            if let Some(recipient) = &entry.recipient_name {
                header_text.push_str(&format!(" → {recipient}"));
            }
            if let Some(reply_to) = &entry.reply_to_name {
                header_text.push_str(&format!(" · 回复 {reply_to}"));
            }
            let sender_color = match entry.role {
                TimelineRole::Assistant => theme.success,
                _ => theme.primary,
            };
            let mut header = h_flex().w_full().min_w_0().gap_2().items_center().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(sender_color)
                    .child(header_text),
            );
            if let Some(status) = entry_status_label(entry.status.as_deref()) {
                let color = if matches!(entry.status.as_deref(), Some("failed" | "cancelled")) {
                    theme.danger
                } else if entry.status.as_deref() == Some("processing") {
                    theme.primary
                } else {
                    theme.muted_foreground
                };
                header = header.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .text_color(color)
                        .child(status),
                );
            }
            if entry.can_cancel {
                header = header.child(
                    Button::new(("chat-cancel-peer", index))
                        .small()
                        .label("取消")
                        .on_click(cx.listener(|view, _, _, cx| view.cancel_active_turn(cx))),
                );
            }
            let bubble_bg = match entry.role {
                TimelineRole::Assistant => theme.muted.alpha(0.38),
                _ => theme.primary.alpha(0.08),
            };
            let bubble_border = match entry.role {
                TimelineRole::Assistant => None,
                _ => Some(theme.primary.alpha(0.18)),
            };
            let mut bubble = div().min_w_0().rounded(px(14.)).bg(bubble_bg).px_3().py_2();
            if let Some(border) = bubble_border {
                bubble = bubble.border_1().border_color(border);
            }
            bubble = bubble.child(content);
            scroll = scroll.child(
                h_flex().w_full().justify_start().mb_3().child(
                    v_flex()
                        .max_w(relative(0.92))
                        .min_w_0()
                        .gap_1()
                        .child(header)
                        .child(bubble),
                ),
            );
        }
        scroll
    }
}

fn entry_status_label(status: Option<&str>) -> Option<&'static str> {
    match status? {
        "queued" => Some("排队中"),
        "processing" => Some("处理中"),
        "failed" => Some("失败"),
        "cancelled" => Some("已取消"),
        _ => None,
    }
}
