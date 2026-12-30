//! Message list rendering for the employee chat panel.

use super::super::EmployeeView;
use super::approval::{ChatTarget, Role, ToolCallStatus};
use gpui_kit::{
    Context, FontWeight, IntoElement, ObjectFit, ParentElement, Styled, StyledImage,
    component::{ActiveTheme, h_flex, text::TextView, v_flex},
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
        let mut scroll = v_flex().w_full().p_3().pb_4();
        if self.chat.messages.is_empty() {
            scroll = scroll.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("向「{}」发送消息开始对话。", target.name)),
            );
        }
        for (index, message) in self.chat.messages.iter().enumerate() {
            match message.role {
                Role::User => {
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
                                        .child("你"),
                                )
                                .when(!message.images.is_empty(), |column| {
                                    let mut images = h_flex().flex_wrap().justify_end().gap_2();
                                    for image in &message.images {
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
                                .when(!message.text.is_empty(), |column| {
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
                                            .child(message.text.clone()),
                                    )
                                }),
                        ),
                    );
                }
                Role::Peer => {
                    let from = message
                        .peer_from
                        .clone()
                        .unwrap_or_else(|| "同事".to_owned());
                    scroll = scroll.child(
                        h_flex().w_full().justify_start().mb_3().child(
                            v_flex()
                                .max_w(relative(0.9))
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.primary)
                                        .child(format!("{from} · 同事消息")),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .rounded(px(14.))
                                        .bg(theme.primary.alpha(0.08))
                                        .border_1()
                                        .border_color(theme.primary.alpha(0.18))
                                        .px_3()
                                        .py_2()
                                        .text_size(px(13.))
                                        .text_color(theme.foreground)
                                        .child(message.text.clone()),
                                ),
                        ),
                    );
                }
                Role::Assistant => {
                    let has_tools = !message.tools.is_empty();
                    let running_tool = message
                        .tools
                        .iter()
                        .any(|tool| tool.status == ToolCallStatus::Running);
                    let thinking = self.chat.streaming
                        && message.text.trim().is_empty()
                        && !message.reasoning.trim().is_empty()
                        && !has_tools;
                    let mut content = v_flex().min_w_0().gap_2();
                    if has_tools {
                        content = content.child(self.chat_tool_process(index, &message.tools, cx));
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
                                        .child(message.reasoning.clone()),
                                ),
                        );
                    } else if !message.text.is_empty() {
                        content = content.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_size(px(13.))
                                .text_color(theme.foreground)
                                .child(
                                    TextView::markdown(
                                        gpui_kit::ElementId::named_usize("employee-chat-md", index),
                                        message.text.clone(),
                                    )
                                    .selectable(true)
                                    .scrollable(false)
                                    .w_full()
                                    .text_size(px(13.))
                                    .text_color(theme.foreground),
                                ),
                        );
                    } else if self.chat.streaming && !has_tools {
                        content = content.child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.muted_foreground)
                                .child("正在回复…"),
                        );
                    } else if !self.chat.streaming && !has_tools && !running_tool {
                        content = content.child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.muted_foreground)
                                .child("（没有回复内容）"),
                        );
                    }
                    scroll = scroll.child(
                        h_flex().w_full().justify_start().mb_3().child(
                            v_flex()
                                .max_w(relative(0.92))
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.success)
                                        .child(target.name.clone()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .rounded(px(14.))
                                        .bg(theme.muted.alpha(0.38))
                                        .px_3()
                                        .py_2()
                                        .child(content),
                                ),
                        ),
                    );
                }
            }
        }
        for pending in &self.chat.pending_interjections {
            scroll = scroll.child(
                h_flex().w_full().justify_end().mb_3().child(
                    v_flex()
                        .max_w(relative(0.86))
                        .items_end()
                        .gap_1()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.primary)
                                        .child("你 · 插话"),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child("下一步送达"),
                                ),
                        )
                        .when(!pending.attachments.is_empty(), |column| {
                            let mut images = h_flex().flex_wrap().justify_end().gap_2();
                            for image in &pending.attachments {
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
                        .child(
                            div()
                                .min_w_0()
                                .rounded(px(14.))
                                .bg(theme.primary.alpha(0.08))
                                .border_1()
                                .border_color(theme.primary.alpha(0.22))
                                .px_3()
                                .py_2()
                                .text_size(px(13.))
                                .text_color(theme.foreground)
                                .child(pending.text.clone()),
                        ),
                ),
            );
        }
        scroll
    }
}
