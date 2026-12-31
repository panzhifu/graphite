//! Chat event handling, completion and cancellation flows.

use super::super::EmployeeView;
use super::approval::{
    self, ChatEvent, ChatToolCall, PendingApproval, PendingForm, PendingFormField, Role,
    ToolCallStatus, error_message,
};
use crate::company_workbench::task_activity::{self, TaskActivityStatus};
use gpui_kit::{Context, Window};
use pg_agent_core::{AgentStreamEvent, SessionEvent};
use pg_notify::NotificationSink as _;
use pg_notify::{Notification, NotificationLevel};

fn tool_changes_people(name: &str) -> bool {
    matches!(
        name,
        "company.member.recruit"
            | "company.member.update"
            | "company.member.dismiss"
            | "company.avatar.save"
            | "company.avatar.rollback"
            | "company.skill.manage_own"
            | "company.skill.install"
            | "company.skill.update"
            | "company.skill.uninstall"
            | "company.skill.set_enabled"
            | "company.permission"
            | "company.department.create"
            | "company.department.update"
            | "company.department.delete"
            | "company.memory.propose"
            | "company.memory.review"
            | "company.memory.supersede"
            | "company.memory.disable"
            | "company.memory.forget"
            | "company.memory.archive"
    )
}

fn tool_task_id(tool: &ChatToolCall) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(&tool.arguments)
        .ok()
        .and_then(|arguments| {
            arguments
                .get("task_id")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
}

impl EmployeeView {
    fn running_tool_task_id(&self, name: &str) -> Option<String> {
        self.chat
            .messages
            .iter()
            .rev()
            .filter(|message| message.role == Role::Assistant)
            .flat_map(|message| message.tools.iter().rev())
            .find(|tool| tool.name == name && tool.status == ToolCallStatus::Running)
            .and_then(tool_task_id)
    }

    pub(super) fn handle_chat_event(&mut self, event: ChatEvent, cx: &mut Context<Self>) {
        match event {
            ChatEvent::Delta(delta) => {
                if self.chat.cancel.is_cancelled() {
                    return;
                }
                if let Some(message) = self
                    .chat
                    .messages
                    .iter_mut()
                    .rev()
                    .find(|message| message.role == Role::Assistant)
                {
                    message.text.push_str(&delta);
                }
                if let Some(target) = self.chat.target.as_ref() {
                    self.speech.text_delta(&target.id, &delta);
                }
                self.schedule_chat_stream_notify(cx);
            }
            ChatEvent::Reasoning(delta) => {
                if self.chat.cancel.is_cancelled() {
                    return;
                }
                if let Some(message) = self
                    .chat
                    .messages
                    .iter_mut()
                    .rev()
                    .find(|message| message.role == Role::Assistant)
                {
                    message.reasoning.push_str(&delta);
                }
                self.schedule_chat_stream_notify(cx);
            }
            ChatEvent::ToolCall { name, arguments } => {
                if self.chat.cancel.is_cancelled() {
                    return;
                }
                if let Some(task_id) = arguments
                    .get("task_id")
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    task_activity::record(
                        task_id,
                        TaskActivityStatus::Running,
                        "tool",
                        format!("调用 {name}"),
                    );
                }
                let message = approval::assistant_message_mut(&mut self.chat.messages);
                if let Some(target) = self.chat.target.as_ref() {
                    self.speech
                        .tool_status(&target.id, &format!("正在处理 {name}"));
                }
                message.tools.push(ChatToolCall::new(name, &arguments));
                self.follow_chat_bottom();
                cx.notify();
            }
            ChatEvent::ToolResult { name, ok, output } => {
                if self.chat.cancel.is_cancelled() {
                    return;
                }
                let task_id = self.running_tool_task_id(&name);
                let message = approval::assistant_message_mut(&mut self.chat.messages);
                approval::record_tool_result(message, &name, ok, output);
                if let Some(task_id) = task_id {
                    task_activity::record(
                        &task_id,
                        if ok {
                            TaskActivityStatus::Completed
                        } else {
                            TaskActivityStatus::Error
                        },
                        "tool",
                        format!("{name} {}", if ok { "完成" } else { "失败" }),
                    );
                }
                self.follow_chat_bottom();
                cx.notify();
            }
            ChatEvent::ToolProgress { name, progress } => {
                if let Some(target) = self.chat.target.as_ref()
                    && !progress.trim().is_empty()
                {
                    self.speech.tool_status(&target.id, &progress);
                }
                if let Some(task_id) = self.running_tool_task_id(&name) {
                    task_activity::record(
                        &task_id,
                        TaskActivityStatus::Running,
                        "tool",
                        format!("{name} · {}", progress.trim()),
                    );
                }
                self.apply_tool_progress(name, progress, cx);
            }
            ChatEvent::InterjectionsDelivered { items } => {
                self.apply_interjections_delivered(items, cx);
            }
            ChatEvent::Approval {
                id,
                agent,
                tool,
                arguments,
                reply,
            } => {
                if self.chat.cancel.is_cancelled() {
                    let _ = reply.send(false);
                    return;
                }
                self.chat.approval = Some(PendingApproval {
                    id,
                    agent,
                    tool,
                    arguments,
                    reply,
                });
                cx.notify();
            }
            ChatEvent::Form {
                id,
                agent,
                request,
                reply,
            } => {
                if self.chat.cancel.is_cancelled() {
                    let _ = reply.send(None);
                    return;
                }
                self.chat.form = Some(PendingForm {
                    id,
                    agent,
                    title: request.title,
                    description: request.description,
                    url: request.url,
                    fields: request
                        .fields
                        .into_iter()
                        .map(|field| PendingFormField {
                            field,
                            input: None,
                            selected: None,
                        })
                        .collect(),
                    reply,
                });
                cx.notify();
            }
            ChatEvent::Finished(session, result, save_error) => {
                let previous_len = self.chat.session.len();
                let members_changed = session.events().skip(previous_len).any(|event| {
                    matches!(
                        event,
                        SessionEvent::ToolResult { name, ok: true, .. }
                            if tool_changes_people(name)
                    )
                });
                let target_id = self.chat.target.as_ref().map(|target| target.id.clone());
                let final_text = self
                    .chat
                    .messages
                    .iter()
                    .rev()
                    .find(|message| message.role == Role::Assistant)
                    .map(|message| message.text.clone())
                    .unwrap_or_default();
                self.chat.session = *session;
                self.chat.metrics_dirty = true;
                self.chat.streaming = false;
                self.chat.approval = None;
                self.chat.form = None;
                approval::mark_unfinished_tools(
                    &mut self.chat.messages,
                    "未完成（回复已结束或被取消）",
                );
                if members_changed && !self.chat.cancel.is_cancelled() {
                    self.refresh_employees_in_place(cx);
                    self.reload_slash_catalog(cx);
                }
                if self.chat.cancel.is_cancelled() {
                    if let Some(id) = target_id.as_deref() {
                        self.speech.finish_turn(id, &final_text);
                    }
                    if let Some(error) = save_error {
                        self.chat.error = Some(format!("会话保存失败 · {error}"));
                    }
                    cx.notify();
                    return;
                }
                if let Err(error) = &result {
                    self.chat_failed(error_message(error), cx);
                    return;
                }
                if let Some(last) = self.chat.messages.last_mut()
                    && last.role == Role::Assistant
                    && last.text.trim().is_empty()
                {
                    last.text = "（没有回复内容）".into();
                }
                if let Some(id) = target_id.as_deref() {
                    let final_text = self
                        .chat
                        .messages
                        .iter()
                        .rev()
                        .find(|message| message.role == Role::Assistant)
                        .map(|message| message.text.clone())
                        .unwrap_or(final_text);
                    self.speech.finish_turn(id, &final_text);
                    if !self.window_active
                        && let Some(target) = self.chat.target.as_ref()
                    {
                        self.notifications.notify(
                            crate::employee::notification_actions::chat_reply_notification(
                                &target.id,
                                &target.name,
                                &final_text,
                            ),
                        );
                    }
                }
                if let Some(error) = save_error {
                    self.chat.error = Some(format!("会话保存失败 · {error}"));
                }
                if let Some((texts, attachments)) = self.drain_unsent_interjections() {
                    let text = texts.join("\n\n");
                    self.begin_chat_turn(text, attachments, None, cx);
                    return;
                }
                self.follow_chat_bottom();
                cx.notify();
            }
            ChatEvent::Failed(message) => {
                self.chat.approval = None;
                self.chat.form = None;
                if !self.chat.cancel.is_cancelled() {
                    self.chat_failed(message, cx);
                }
            }
        }
    }

    pub(super) fn chat_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.finish_chat(Some(message), cx);
    }

    pub(super) fn finish_chat(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if let Some(form) = self.chat.form.take() {
            let _ = form.reply.send(None);
        }
        self.chat.speak_reply = false;
        self.stop_speech_output();
        if let Some(target) = self.chat.target.as_ref() {
            self.speech.fail_turn(&target.id);
        }
        self.chat.streaming = false;
        self.chat.error = error;
        approval::mark_unfinished_tools(&mut self.chat.messages, "未完成（回复失败或被取消）");
        if self.chat.messages.last().is_some_and(|last| {
            last.role == Role::Assistant && last.text.trim().is_empty() && last.tools.is_empty()
        }) {
            self.chat.messages.pop();
        }
        cx.notify();
    }

    pub(super) fn cancel_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_id = self.chat.target.as_ref().map(|target| target.id.clone());
        let cancelled_active = target_id
            .as_deref()
            .is_some_and(|id| self.chat_busy.cancel_active(id));
        if !self.chat.streaming {
            if cancelled_active {
                if let Some(pending) = self.chat.approval.take() {
                    let _ = pending.reply.send(false);
                }
                self.chat.cancel.cancel();
                self.stop_speech_output();
                self.refresh_chat_timeline_if_active(cx);
                self.notifications.notify(
                    Notification::new("取消处理", "已请求取消后台消息处理")
                        .with_level(NotificationLevel::Info),
                );
            } else {
                self.notifications.notify(
                    Notification::new("取消处理", "当前没有正在运行的可取消回合")
                        .with_level(NotificationLevel::Warning),
                );
            }
            cx.notify();
            return;
        }
        if let Some(pending) = self.chat.approval.take() {
            let _ = pending.reply.send(false);
        }
        self.chat.cancel.cancel();
        self.stop_speech_output();
        self.finish_chat(None, cx);
        self.refresh_chat_timeline_if_active(cx);
        self.restore_unsent_interjections(window, cx);
    }

    pub(super) fn cancel_active_turn(&mut self, cx: &mut Context<Self>) {
        let cancelled = self
            .chat
            .target
            .as_ref()
            .is_some_and(|target| self.chat_busy.cancel_active(&target.id));
        if !cancelled {
            self.notifications.notify(
                Notification::new("取消处理", "当前没有正在运行的可取消回合")
                    .with_level(NotificationLevel::Warning),
            );
        }
        cx.notify();
    }

    pub(super) fn select_chat_form_option(
        &mut self,
        field_index: usize,
        option: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &mut self.chat.form
            && let Some(field) = form.fields.get_mut(field_index)
        {
            field.selected = Some(option);
            cx.notify();
        }
    }

    pub(super) fn submit_chat_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.chat.form.take() else {
            return;
        };
        let mut values = std::collections::BTreeMap::new();
        for field in &form.fields {
            let value = match &field.selected {
                Some(selected) => selected.clone(),
                None => match &field.input {
                    Some(input) => input.read(cx).value().trim().to_owned(),
                    None => String::new(),
                },
            };
            if field.field.required && value.is_empty() {
                self.chat.error = Some(format!("请填写：{}", field.field.label));
                self.chat.form = Some(form);
                cx.notify();
                return;
            }
            if !value.is_empty() {
                values.insert(field.field.id.clone(), value);
            }
        }
        let _ = form
            .reply
            .send(Some(pg_agent_core::BackendFormResponse { values }));
        self.chat.error = None;
        cx.notify();
    }

    pub(super) fn open_chat_form_url(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.chat.form.as_ref().and_then(|form| form.url.clone()) else {
            return;
        };
        if let Err(error) = approval::open_external_url(&url) {
            self.chat.error = Some(error);
        }
        cx.notify();
    }

    pub(super) fn cancel_chat_form(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.chat.form.take() {
            let _ = form.reply.send(None);
        }
        cx.notify();
    }

    pub(super) fn resolve_chat_approval(&mut self, allow: bool, cx: &mut Context<Self>) {
        if let Some(pending) = self.chat.approval.take() {
            let _ = pending.reply.send(allow);
        }
        cx.notify();
    }
}

pub(super) fn forward_chat_event(tx: &async_channel::Sender<ChatEvent>, event: AgentStreamEvent) {
    match event {
        AgentStreamEvent::TextDelta(delta) => {
            let _ = tx.send_blocking(ChatEvent::Delta(delta));
        }
        AgentStreamEvent::ReasoningDelta(delta) => {
            let _ = tx.send_blocking(ChatEvent::Reasoning(delta));
        }
        AgentStreamEvent::ToolCall { name, arguments } => {
            let _ = tx.send_blocking(ChatEvent::ToolCall { name, arguments });
        }
        AgentStreamEvent::ToolResult { name, ok, output } => {
            let _ = tx.send_blocking(ChatEvent::ToolResult { name, ok, output });
        }
        AgentStreamEvent::ToolProgress { name, progress } => {
            let _ = tx.send_blocking(ChatEvent::ToolProgress {
                name,
                progress: progress.render_text(),
            });
        }
        AgentStreamEvent::InterjectionsDelivered { items } => {
            let _ = tx.send_blocking(ChatEvent::InterjectionsDelivered { items });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::tool_changes_people;

    #[test]
    fn profile_and_skill_mutations_refresh_people() {
        for name in [
            "company.member.update",
            "company.skill.manage_own",
            "company.skill.uninstall",
            "company.avatar.rollback",
            "company.permission",
            "company.memory.forget",
        ] {
            assert!(tool_changes_people(name), "{name}");
        }
        for name in [
            "company.skill.load",
            "company.member.query",
            "company.department.query",
            "company.memory.query",
            "developer.shell",
        ] {
            assert!(!tool_changes_people(name), "{name}");
        }
        assert!(tool_changes_people("company.department.delete"));
        assert!(tool_changes_people("company.memory.propose"));
    }
}
