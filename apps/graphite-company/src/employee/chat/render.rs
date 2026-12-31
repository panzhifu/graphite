//! Employee chat panel frame and composer rendering.

use super::super::{
    EmployeeView, HistoryNext, HistoryNextDirect, HistoryPrevious, HistoryPreviousDirect,
    SlashMenuAccept, SlashMenuClose,
};
use super::approval::truncate_chars;
use super::images;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled, Window,
    assets::IconName,
    component::{
        ActiveTheme, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Textarea,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use gpui_kit::{
    ElementId,
    component::input::{Input, InputState},
};
use pg_canvas_ui::{scroll::floating_scrollbar, voice::voice_panel};

impl EmployeeView {
    pub(crate) fn chat_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.chat.visible {
            return None;
        }
        if let Some(form) = &mut self.chat.form {
            for field in &mut form.fields {
                if field.field.options.is_empty() && field.input.is_none() {
                    let secret = field.field.secret;
                    field.input = Some(cx.new(|cx| {
                        let state = InputState::new(window, cx);
                        if secret { state.masked(true) } else { state }
                    }));
                }
            }
        }
        let target = self.chat.target.clone()?;
        let scroll = self.chat_messages(&target, cx);
        let theme = cx.theme().clone();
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
                    .on_scroll(cx.listener(|view, event: &gpui_kit::ScrollEvent, _, cx| {
                        if view.on_chat_scroll(&event.delta) {
                            cx.notify();
                        }
                    }))
                    .child(scroll),
            )
            .child(floating_scrollbar(&self.chat.scroll, cx));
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
                    .when(
                        self.chat.streaming || self.chat_busy.is_peer_busy(&target.id),
                        |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(theme.primary)
                                    .child(if self.chat.streaming {
                                        "回复中…"
                                    } else {
                                        "消息处理中…"
                                    }),
                            )
                            .child(
                                Button::new("chat-cancel-active")
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.cancel_chat(window, cx)
                                    })),
                            )
                        },
                    )
                    .when(
                        !self.chat.streaming && !self.chat_busy.is_peer_busy(&target.id),
                        |row| {
                            row.child(
                                Button::new("chat-new-session")
                                    .small()
                                    .label("新会话")
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.new_chat_session(cx)),
                                    ),
                            )
                        },
                    ),
            )
            .child(scroll_area);
        let snapshot = self.context_meter_snapshot();
        let dock = self.chat_status_dock(snapshot.as_ref(), cx);
        if let Some(dock) = dock {
            let mut footer = v_flex()
                .relative()
                .w_full()
                .border_t_1()
                .border_color(theme.border.alpha(0.6))
                .child(dock);
            if self.chat.context_open
                && let Some(snapshot) = &snapshot
            {
                footer = footer.child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .right(px(8.))
                        .bottom(px(34.))
                        .child(self.context_meter_panel(snapshot, cx)),
                );
            }
            panel = panel.child(footer);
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
        if let Some(form) = &self.chat.form {
            let mut card = v_flex()
                .gap_2()
                .p_3()
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.primary.alpha(0.05))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.primary)
                        .child(match form.agent.as_deref() {
                            Some(agent) => format!("需要填写 · {agent} · {}", form.title),
                            None => format!("需要填写 · {}", form.title),
                        }),
                );
            if !form.description.trim().is_empty() {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(form.description.clone()),
                );
            }
            if let Some(url) = &form.url {
                card = card.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(truncate_chars(url, 120)),
                        )
                        .child(
                            Button::new("chat-form-open-url")
                                .small()
                                .label("打开链接")
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.open_chat_form_url(cx)),
                                ),
                        ),
                );
            }
            for (index, field) in form.fields.iter().enumerate() {
                let label = if field.field.required {
                    format!("{} *", field.field.label)
                } else {
                    field.field.label.clone()
                };
                let mut column = v_flex().gap_1().child(div().text_xs().child(label));
                if let Some(description) = &field.field.description {
                    column = column.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(description.clone()),
                    );
                }
                if !field.field.options.is_empty() {
                    let mut options = h_flex().gap_2().flex_wrap();
                    for option in &field.field.options {
                        let selected = field.selected.as_deref() == Some(option.as_str());
                        let value = option.clone();
                        let button = Button::new(ElementId::Name(
                            format!("chat-form-{index}-{option}").into(),
                        ))
                        .small()
                        .label(option.clone())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.select_chat_form_option(index, value.clone(), cx)
                        }));
                        options = options.child(if selected { button.primary() } else { button });
                    }
                    column = column.child(options);
                } else if let Some(input) = &field.input {
                    column = column.child(Input::new(input));
                }
                card = card.child(column);
            }
            card = card.child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("chat-form-submit")
                            .primary()
                            .small()
                            .label("提交")
                            .on_click(cx.listener(|view, _, _, cx| view.submit_chat_form(cx))),
                    )
                    .child(
                        Button::new("chat-form-cancel")
                            .small()
                            .label("取消")
                            .on_click(cx.listener(|view, _, _, cx| view.cancel_chat_form(cx))),
                    ),
            );
            panel = panel.child(card);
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
        Some(panel.into_any_element())
    }

    pub(crate) fn chat_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.chat.visible {
            return None;
        }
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
            .on_action(cx.listener(|view, _: &HistoryPreviousDirect, window, cx| {
                view.chat_history_previous_direct(window, cx)
            }))
            .on_action(cx.listener(|view, _: &HistoryNextDirect, window, cx| {
                view.chat_history_next_direct(window, cx)
            }))
            .on_action(cx.listener(|view, _: &SlashMenuAccept, window, cx| {
                view.accept_slash_menu_tab(window, cx)
            }))
            .on_action(
                cx.listener(|view, _: &SlashMenuClose, _window, cx| view.close_slash_menu(cx)),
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
        let has_content =
            !input.read(cx).value().trim().is_empty() || !self.chat.attachments.is_empty();
        let peer_busy = self
            .chat
            .target
            .as_ref()
            .is_some_and(|target| self.chat_busy.is_peer_busy(&target.id));
        let busy = self.chat.streaming || peer_busy;
        if busy {
            row = row.child(
                Button::new("chat-cancel")
                    .small()
                    .icon(IconName::Square)
                    .tooltip(if self.chat.streaming {
                        "停止"
                    } else {
                        "取消处理中的消息"
                    })
                    .on_click(cx.listener(|view, _, window, cx| view.cancel_chat(window, cx))),
            );
        }
        if !busy || has_content {
            row = row.child(
                Button::new("chat-send")
                    .primary()
                    .small()
                    .icon(IconName::ArrowUp)
                    .tooltip(if self.chat.streaming {
                        "插话（下一步送达）"
                    } else if peer_busy {
                        "发送（打断后台消息处理）"
                    } else {
                        "发送"
                    })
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
        if let Some(menu) = self.slash_menu(cx) {
            column = column.child(menu);
        }
        column = column.child(row);
        Some(column.into_any_element())
    }
}
