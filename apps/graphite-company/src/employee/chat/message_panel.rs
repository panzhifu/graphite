//! Read-only persistent message thread overlay for one employee chat.

use super::super::EmployeeView;
use crate::company_workbench::message_bus::{MessageBus, MessageRecord};
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled,
    component::{
        ActiveTheme, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;
use pg_employee::directory::compat::DirectoryCompany;
use std::collections::{BTreeMap, HashMap};

impl EmployeeView {
    pub(super) fn toggle_chat_messages(&mut self, cx: &mut Context<Self>) {
        if self.chat.messages_open {
            self.chat.messages_open = false;
            cx.notify();
            return;
        }
        let Some(target) = self.chat.target.as_ref() else {
            return;
        };
        match load_employee_messages(&target.id) {
            Ok(entries) => {
                self.chat.message_entries = entries;
                self.chat.messages_open = true;
                self.chat.messages_scroll = gpui_kit::ScrollHandle::new();
                self.chat.error = None;
                let target_id = target.id.clone();
                self.mark_employee_messages_read(&target_id, cx);
            }
            Err(error) => {
                self.chat.error = Some(format!("读取消息失败 · {error}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn refresh_message_panel_if_open(&mut self, cx: &mut Context<Self>) {
        if !self.chat.messages_open {
            return;
        }
        let Some(target) = self.chat.target.as_ref() else {
            return;
        };
        let employee_id = target.id.clone();
        let Ok(entries) = load_employee_messages(&employee_id) else {
            return;
        };
        if entries != self.chat.message_entries {
            self.chat.message_entries = entries;
            let root = pg_config::FileConfigStore::default_directory();
            let path = root.join("agent-company/agent_company.db");
            if path.exists()
                && let Ok(bus) = MessageBus::open(&path)
            {
                let _ = bus.mark_read(&employee_id);
            }
            self.refresh_unread_counts(cx);
            cx.notify();
        }
    }

    pub(super) fn chat_message_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.chat.messages_open {
            return None;
        }
        let theme = cx.theme();
        let roster = roster_names();
        let mut groups: BTreeMap<i64, Vec<&MessageRecord>> = BTreeMap::new();
        for record in &self.chat.message_entries {
            groups.entry(record.thread_id).or_default().push(record);
        }
        let mut threads: Vec<(i64, Vec<&MessageRecord>)> = groups.into_iter().collect();
        threads.sort_by(|left, right| {
            right
                .1
                .iter()
                .map(|record| record.message_id)
                .max()
                .cmp(&left.1.iter().map(|record| record.message_id).max())
        });

        let mut list = v_flex().w_full().p_3().gap_3();
        if threads.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("暂无员工消息。通过 company.message.send 发出的消息会记录在这里。"),
            );
        }
        for (thread_id, mut records) in threads {
            records.sort_by_key(|record| record.message_id);
            let mut thread_box = v_flex()
                .w_full()
                .gap_2()
                .p_2()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(format!("线程 #{thread_id}")),
                );
            for record in records {
                let sender = display_name(&roster, &record.sender_employee_id);
                let recipients: Vec<String> = record
                    .deliveries
                    .iter()
                    .map(|delivery| {
                        let name = display_name(&roster, &delivery.recipient_employee_id);
                        let error = delivery
                            .error
                            .as_deref()
                            .map(|error| format!("：{error}"))
                            .unwrap_or_default();
                        format!("{name} · {}{error}", status_label(&delivery.status))
                    })
                    .collect();
                let header = if recipients.is_empty() {
                    sender
                } else {
                    format!("{sender} → {}", recipients.join("，"))
                };
                thread_box = thread_box.child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .rounded(px(8.))
                        .bg(theme.muted.alpha(0.25))
                        .p_2()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.))
                                        .text_color(theme.foreground)
                                        .child(header),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child(format_time(record.created_at)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(12.))
                                .text_color(theme.foreground)
                                .child(record.body.clone()),
                        ),
                );
            }
            list = list.child(thread_box);
        }

        let panel = v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .rounded(px(16.))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("消息记录"),
                    )
                    .child(
                        Button::new("chat-messages-close")
                            .ghost()
                            .xsmall()
                            .label("关闭")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.chat.messages_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("employee-chat-messages-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.chat.messages_scroll)
                            .child(list),
                    )
                    .child(floating_scrollbar(&self.chat.messages_scroll, cx)),
            );
        Some(panel.into_any_element())
    }
}

fn load_employee_messages(employee_id: &str) -> Result<Vec<MessageRecord>, String> {
    let root = pg_config::FileConfigStore::default_directory();
    let path = root.join("agent-company/agent_company.db");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bus = MessageBus::open(&path).map_err(|error| error.to_string())?;
    bus.involving(employee_id, 100)
        .map_err(|error| error.to_string())
}

fn roster_names() -> HashMap<String, String> {
    let root = pg_config::FileConfigStore::default_directory();
    let Ok(company) = DirectoryCompany::open_at(&root) else {
        return HashMap::new();
    };
    let Ok(snapshot) = company.directory().snapshot() else {
        return HashMap::new();
    };
    snapshot
        .employees
        .into_iter()
        .map(|node| {
            let id = node.employee_id.to_string();
            let display = if node.profile.display_number.is_empty() {
                id.clone()
            } else {
                node.profile.display_number.clone()
            };
            (id, format!("{}（{display}）", node.profile.name))
        })
        .collect()
}

fn display_name(roster: &HashMap<String, String>, employee_id: &str) -> String {
    roster
        .get(employee_id)
        .cloned()
        .unwrap_or_else(|| employee_id.to_owned())
}

fn status_label(status: &str) -> &'static str {
    match status {
        "queued" => "排队中",
        "processing" => "处理中",
        "replied" => "已回复",
        "failed" => "失败",
        "delivered" => "已送达",
        _ => "未知",
    }
}

fn format_time(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        day_seconds / 3_600,
        (day_seconds % 3_600) / 60
    )
}

fn civil_from_days(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}
