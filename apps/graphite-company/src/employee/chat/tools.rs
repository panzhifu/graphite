//! Tool-call process timeline rendered inside employee chat bubbles.

use super::super::EmployeeView;
use super::approval::{ChatToolCall, ToolCallStatus, truncate_chars};
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, Styled,
    assets::IconName,
    component::{ActiveTheme, Icon, Theme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};

impl EmployeeView {
    pub(super) fn chat_tool_process(
        &self,
        message_index: usize,
        tools: &[ChatToolCall],
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let running = tools
            .iter()
            .filter(|tool| tool.status == ToolCallStatus::Running)
            .count();
        let mut section = v_flex().w_full().min_w_0().gap(px(5.)).child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(format!("工具调用 · {} 步", tools.len())),
                )
                .when(running > 0, |row| {
                    row.child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(theme.primary.alpha(0.14))
                            .text_size(px(9.5))
                            .text_color(theme.primary)
                            .child(format!("{running} 运行中")),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(9.5))
                        .text_color(theme.muted_foreground.alpha(0.75))
                        .child("点击单步查看参数与输出"),
                ),
        );
        for (tool_index, tool) in tools.iter().enumerate() {
            let expanded = self
                .chat
                .expanded_tools
                .contains(&(message_index, tool_index));
            let toggle_key = (message_index, tool_index);
            let row_id = message_index * 1024 + tool_index;
            let (status_icon, status_color, status_label) = match tool.status {
                ToolCallStatus::Running => (IconName::RefreshCw, theme.primary, "运行中"),
                ToolCallStatus::Succeeded => (IconName::CircleCheck, theme.success, "完成"),
                ToolCallStatus::Failed => (IconName::CircleAlert, theme.danger, "失败"),
            };
            let border = match tool.status {
                ToolCallStatus::Running => theme.primary.alpha(0.28),
                ToolCallStatus::Succeeded => theme.border.alpha(0.75),
                ToolCallStatus::Failed => theme.danger.alpha(0.35),
            };
            let mut card = v_flex()
                .w_full()
                .min_w_0()
                .rounded(px(9.))
                .border_1()
                .border_color(border)
                .bg(theme.background.alpha(0.55))
                .child(
                    h_flex()
                        .id(("chat-tool-toggle", row_id))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(5.))
                        .cursor_pointer()
                        .child(
                            Icon::new(status_icon)
                                .size(px(12.))
                                .text_color(status_color),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child(tool.name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child(tool.summary.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.5))
                                .text_color(status_color)
                                .child(status_label),
                        )
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(12.))
                            .text_color(theme.muted_foreground),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if !view.chat.expanded_tools.remove(&toggle_key) {
                                view.chat.expanded_tools.insert(toggle_key);
                            }
                            cx.notify();
                        })),
                );
            if expanded {
                let mut details = v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(5.))
                    .px(px(8.))
                    .pb(px(7.))
                    .child(field_label("参数", theme))
                    .child(code_block(
                        &tool.arguments,
                        24,
                        2000,
                        theme.foreground,
                        theme,
                    ));
                match tool.status {
                    ToolCallStatus::Running => {
                        let running_text = if tool.progress.trim().is_empty() {
                            "运行中，等待输出…".to_owned()
                        } else {
                            tool.progress.clone()
                        };
                        details = details.child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child(running_text),
                        );
                    }
                    ToolCallStatus::Succeeded => {
                        details = details
                            .child(field_label("输出", theme))
                            .child(output_block(tool, theme.foreground, theme));
                    }
                    ToolCallStatus::Failed => {
                        details = details
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.danger)
                                    .child("错误输出"),
                            )
                            .child(output_block(tool, theme.danger, theme));
                    }
                }
                card = card.child(details);
            }
            section = section.child(card);
        }
        section.into_any_element()
    }
}

fn field_label(label: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .text_size(px(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .child(label)
}

fn output_block(tool: &ChatToolCall, color: Hsla, theme: &Theme) -> AnyElement {
    if tool.output.trim().is_empty() {
        div()
            .text_size(px(10.5))
            .text_color(theme.muted_foreground)
            .child("（无输出）")
            .into_any_element()
    } else {
        code_block(&tool.output, 60, 4000, color, theme)
    }
}

fn code_block(
    text: &str,
    max_lines: usize,
    max_chars: usize,
    color: Hsla,
    theme: &Theme,
) -> AnyElement {
    let char_count = text.chars().count();
    let clipped = if char_count > max_chars {
        truncate_chars(text, max_chars)
    } else {
        text.to_owned()
    };
    let lines: Vec<&str> = clipped.lines().collect();
    let truncated = char_count > max_chars || lines.len() > max_lines;
    let mut block = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(1.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border.alpha(0.5))
        .bg(theme.muted.alpha(0.22))
        .px(px(7.))
        .py(px(5.))
        .font_family(theme.mono_font_family.clone())
        .text_size(px(10.5))
        .text_color(color);
    for line in lines.iter().take(max_lines) {
        block = block.child(div().min_w_0().child((*line).to_owned()));
    }
    if truncated {
        block = block.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child("…（已截断，完整内容保存在会话日志）"),
        );
    }
    block.into_any_element()
}
