//! Employee conversation panel: left result history and composer under the
//! focused employee. Uses the configured AI provider; voice input reuses the
//! shared component.

mod approval;
mod history;
mod session;
mod vision;

use super::{EmployeeView, HistoryNext, HistoryPrevious};
use crate::company_workbench::company_tools::CompanyRuntime;
use approval::{
    ChatApproval, ChatEvent, ChatMessage, ChatTarget, PendingApproval, Role, VOICE_CREDENTIAL_KEY,
    ai_credential_key, error_message, system_prompt, truncate_chars,
};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable as _, FontWeight, IntoElement, ParentElement,
    ScrollHandle, Styled, Task, Window,
    assets::IconName,
    component::{
        ActiveTheme, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        text::TextView,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use history::InputHistory;
use pg_agent_core::{
    AgentLoop, AgentStreamEvent, CancellationToken, ContextBudget, ModelProviderConfig,
    PermissionMode, Session, SessionEvent, SessionId,
};
use pg_canvas_ui::scroll::floating_scrollbar;
use pg_canvas_ui::voice::{VoiceInput, VoiceInputEvent, voice_panel};

pub(super) struct ChatState {
    target: Option<ChatTarget>,
    input: Option<Entity<InputState>>,
    voice: Option<Entity<VoiceInput>>,
    messages: Vec<ChatMessage>,
    streaming: bool,
    cancel: CancellationToken,
    task: Option<Task<()>>,
    error: Option<String>,
    session: Session,
    generation: u64,
    scroll: ScrollHandle,
    approval: Option<PendingApproval>,
    history: InputHistory,
}

impl Default for ChatState {
    fn default() -> Self {
        Self {
            target: None,
            input: None,
            voice: None,
            messages: Vec::new(),
            streaming: false,
            cancel: CancellationToken::default(),
            task: None,
            error: None,
            session: Session::new(SessionId::generate()),
            generation: 0,
            scroll: ScrollHandle::new(),
            approval: None,
            history: InputHistory::default(),
        }
    }
}

impl ChatState {
    pub(super) fn active(&self) -> bool {
        self.target.is_some()
    }
}

impl EmployeeView {
    fn restore_chat_session(&mut self, employee_id: &str) {
        match session::load_latest(employee_id) {
            Ok(Some(loaded)) => {
                self.chat.messages = session::messages(&loaded);
                self.chat.history = InputHistory::from_session(&loaded);
                self.chat.session = loaded;
            }
            Ok(None) => {
                let fresh = Session::new(SessionId::generate());
                if let Err(error) = session::save(employee_id, &fresh) {
                    self.chat.error = Some(format!("创建会话失败 · {error}"));
                }
                self.chat.session = fresh;
            }
            Err(error) => {
                self.chat.error = Some(format!("读取历史会话失败 · {error}"));
                self.chat.session = Session::new(SessionId::generate());
            }
        }
    }
}

impl EmployeeView {
    pub(super) fn open_chat(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(person) = self.employees.get(index).cloned() else {
            return;
        };
        let target = ChatTarget {
            id: person.id.clone(),
            name: person.name.clone(),
            title: person.title.clone(),
            department: person.department.clone(),
            skills: person.skills.clone(),
        };
        if self
            .chat
            .target
            .as_ref()
            .is_some_and(|current| current.id == target.id)
        {
            self.chat.target = Some(target);
            return;
        }
        self.chat.cancel.cancel();
        self.chat = ChatState::default();
        self.restore_chat_session(&target.id);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(format!("给「{}」发消息…", person.name))
        });
        cx.subscribe_in(
            &input,
            window,
            |view, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => view.send_chat(window, cx),
                InputEvent::Change => view.chat.history.reset_browse(),
                _ => {}
            },
        )
        .detach();
        let voice_config = self.config.voice.clone();
        let voice = cx.new(|cx| VoiceInput::new(voice_config.clone(), None, cx));
        if voice_config.provider == pg_config::VOICE_PROVIDER_CLOUD {
            let credential_task = cx.read_credentials(VOICE_CREDENTIAL_KEY);
            let voice_for_key = voice.clone();
            cx.spawn(async move |weak, cx| {
                if let Ok(Some((_, bytes))) = credential_task.await {
                    let key = String::from_utf8_lossy(&bytes).into_owned();
                    let _ = weak.update(cx, |view, cx| {
                        let config = view.config.voice.clone();
                        voice_for_key.update(cx, |voice, cx| {
                            voice.set_config(config, Some(key), cx);
                            cx.notify();
                        });
                    });
                }
            })
            .detach();
        }
        cx.subscribe_in(
            &voice,
            window,
            |view, _, event: &VoiceInputEvent, window, cx| {
                match event {
                    VoiceInputEvent::Transcript(text) => {
                        if let Some(input) = &view.chat.input {
                            let current = input.read(cx).value().to_string();
                            let next = if current.trim().is_empty() {
                                text.clone()
                            } else {
                                format!("{} {}", current.trim_end(), text)
                            };
                            input.update(cx, |input, cx| input.set_value(next, window, cx));
                            input.focus_handle(cx).focus(window, cx);
                        }
                    }
                    VoiceInputEvent::Error(error) => {
                        view.chat.error = Some(format!("语音输入失败 · {error}"));
                    }
                }
                cx.notify();
            },
        )
        .detach();
        self.chat.target = Some(target);
        self.chat.input = Some(input.clone());
        self.chat.voice = Some(voice);
        self.chat.scroll.scroll_to_bottom();
        input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_chat(&mut self, _cx: &mut Context<Self>) {
        self.chat.cancel.cancel();
        self.chat.task = None;
        self.chat = ChatState::default();
    }

    pub(super) fn send_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.streaming {
            return;
        }
        let Some(target) = self.chat.target.clone() else {
            return;
        };
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.chat.history.record(&text);
        let ai = self.config.ai.clone();
        let max_steps = ai.max_steps.max(2);
        let provider = ai.provider.clone();
        let needs_key = pg_config::ai_requires_api_key(&provider, &ai.base_url);
        let credential_key = ai_credential_key(&provider);
        let credential_task = needs_key.then(|| cx.read_credentials(&credential_key));
        self.chat.error = None;
        self.chat.messages.push(ChatMessage {
            role: Role::User,
            text: text.clone(),
            reasoning: String::new(),
        });
        self.chat.messages.push(ChatMessage {
            role: Role::Assistant,
            text: String::new(),
            reasoning: String::new(),
        });
        self.chat.streaming = true;
        self.chat.generation = self.chat.generation.wrapping_add(1);
        let generation = self.chat.generation;
        self.chat.cancel = CancellationToken::default();
        let cancel = self.chat.cancel.clone();
        self.chat.scroll.scroll_to_bottom();
        let session = self.chat.session.clone();
        let budget = ContextBudget::new(
            ai.context_max_events,
            ai.context_max_chars,
            ai.context_keep_recent,
        );
        cx.notify();
        let task = cx.spawn(async move |weak, cx| {
            let api_key = if let Some(credential_task) = credential_task {
                match credential_task.await {
                    Ok(Some((_, bytes))) => Some(String::from_utf8_lossy(&bytes).into_owned()),
                    Ok(None) => {
                        let _ = weak.update(cx, |view, cx| {
                            if view.chat.generation == generation {
                                view.chat_failed("请先在设置 → AI 保存 API Key".into(), cx);
                            }
                        });
                        return;
                    }
                    Err(_) => {
                        let _ = weak.update(cx, |view, cx| {
                            if view.chat.generation == generation {
                                view.chat_failed("读取 API Key 失败".into(), cx);
                            }
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let config = ModelProviderConfig {
                provider,
                api: ai.api,
                api_key,
                base_url: ai.base_url,
                model: ai.model,
            };
            let adapter = match config.into_adapter() {
                Ok(adapter) => adapter,
                Err(error) => {
                    let _ = weak.update(cx, |view, cx| {
                        if view.chat.generation == generation {
                            view.chat_failed(error_message(&error), cx);
                        }
                    });
                    return;
                }
            };
            let prompt = system_prompt(&target);
            let (tx, rx) = async_channel::unbounded::<ChatEvent>();
            let thread = std::thread::Builder::new()
                .name("employee-chat".into())
                .spawn(move || {
                    let mut optimistic = session.clone();
                    optimistic.append(SessionEvent::User { text: text.clone() });
                    let _ = session::save(&target.id, &optimistic);
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                        || -> Result<
                            (Session, pg_agent_core::AgentResult<pg_agent_core::TurnEndReason>, Option<String>),
                            String,
                        > {
                            let root = pg_config::FileConfigStore::default_directory();
                            let own_avatar = vision::own_avatar_images(&root, &target.id);
                            let knowledge = crate::company_workbench::knowledge::knowledge_for_employee(
                                &root,
                                &target.id,
                            );
                            let runtime = CompanyRuntime::open_at(&root, &target.id)
                                .map_err(|error| format!("初始化公司工具失败 · {error}"))?;
                            let dispatcher = runtime.into_dispatcher();
                            let approval = ChatApproval {
                                events: tx.clone(),
                                cancel: cancel.clone(),
                            };
                            let agent = AgentLoop::new(adapter, dispatcher, max_steps)
                                .with_system_prompt(prompt)
                                .with_context_budget(budget)
                                .with_permission(PermissionMode::Trust)
                                .with_approval(Box::new(approval))
                                .with_turn_images(own_avatar)
                                .with_knowledge(knowledge);
                            let mut local = session;
                            let result = agent.run_turn_stream_with_cancel(
                                &mut local,
                                text,
                                &mut |event| {
                                    match event {
                                        AgentStreamEvent::TextDelta(delta) => {
                                            let _ = tx.send_blocking(ChatEvent::Delta(delta));
                                        }
                                        AgentStreamEvent::ReasoningDelta(delta) => {
                                            let _ = tx.send_blocking(ChatEvent::Reasoning(delta));
                                        }
                                        _ => {}
                                    }
                                    Ok(())
                                },
                                &cancel,
                            );
                            let save_error = session::save(&target.id, &local).err();
                            Ok((local, result, save_error))
                        },
                    ));
                    match outcome {
                        Ok(Ok((local, result, save_error))) => {
                            let _ = tx.send_blocking(ChatEvent::Finished(
                                Box::new(local),
                                result.map(|_| ()),
                                save_error,
                            ));
                        }
                        Ok(Err(message)) => {
                            let _ = tx.send_blocking(ChatEvent::Failed(message));
                        }
                        Err(_) => {
                            let _ = tx.send_blocking(ChatEvent::Failed(
                                "回复线程异常退出，请重试".into(),
                            ));
                        }
                    }
                });
            if thread.is_err() {
                let _ = weak.update(cx, |view, cx| {
                    if view.chat.generation == generation {
                        view.chat_failed("无法启动对话线程".into(), cx);
                    }
                });
                return;
            }
            while let Ok(event) = rx.recv().await {
                if weak
                    .update(cx, |view, cx| {
                        if view.chat.generation == generation {
                            view.handle_chat_event(event, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
            let _ = weak.update(cx, |view, cx| {
                if view.chat.generation == generation && view.chat.streaming {
                    view.chat_failed("回复意外中断，请重试".into(), cx);
                }
            });
        });
        self.chat.task = Some(task);
    }

    fn handle_chat_event(&mut self, event: ChatEvent, cx: &mut Context<Self>) {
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
                self.chat.scroll.scroll_to_bottom();
                cx.notify();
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
                self.chat.scroll.scroll_to_bottom();
                cx.notify();
            }
            ChatEvent::Approval {
                id,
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
                    tool,
                    arguments,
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
                            if name == "company.member.recruit"
                                || name == "company.member.update"
                                || name == "company.member.dismiss"
                    )
                });
                self.chat.session = *session;
                self.chat.streaming = false;
                self.chat.approval = None;
                if members_changed && !self.chat.cancel.is_cancelled() {
                    self.refresh_employees_in_place(cx);
                }
                if self.chat.cancel.is_cancelled() {
                    if let Some(error) = save_error {
                        self.chat.error = Some(format!("会话保存失败 · {error}"));
                    }
                    cx.notify();
                    return;
                }
                if let Err(error) = result {
                    self.chat_failed(error_message(&error), cx);
                    return;
                } else if let Some(last) = self.chat.messages.last_mut()
                    && last.role == Role::Assistant
                    && last.text.trim().is_empty()
                {
                    last.text = "（没有回复内容）".into();
                }
                if let Some(error) = save_error {
                    self.chat.error = Some(format!("会话保存失败 · {error}"));
                }
                self.chat.scroll.scroll_to_bottom();
                cx.notify();
            }
            ChatEvent::Failed(message) => {
                self.chat.approval = None;
                if !self.chat.cancel.is_cancelled() {
                    self.chat_failed(message, cx);
                }
            }
        }
    }

    fn chat_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.chat.streaming = false;
        self.chat.error = Some(message);
        if self
            .chat
            .messages
            .last()
            .is_some_and(|last| last.role == Role::Assistant && last.text.trim().is_empty())
        {
            self.chat.messages.pop();
        }
        cx.notify();
    }

    fn cancel_chat(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.chat.approval.take() {
            let _ = pending.reply.send(false);
        }
        self.chat.cancel.cancel();
        self.chat_failed("已取消本次回复".into(), cx);
    }

    fn resolve_chat_approval(&mut self, allow: bool, cx: &mut Context<Self>) {
        if let Some(pending) = self.chat.approval.take() {
            let _ = pending.reply.send(allow);
        }
        cx.notify();
    }

    pub(super) fn chat_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.chat.target.as_ref()?;
        let theme = cx.theme();
        let mut scroll = v_flex().w_full().p_3();
        if self.chat.messages.is_empty() {
            scroll = scroll.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("向「{}」发送消息开始对话。", target.name)),
            );
        }
        for (index, message) in self.chat.messages.iter().enumerate() {
            let (label, color) = match message.role {
                Role::User => ("你", theme.primary),
                Role::Assistant => (target.name.as_str(), theme.success),
            };
            let thinking = message.role == Role::Assistant
                && self.chat.streaming
                && message.text.trim().is_empty()
                && !message.reasoning.trim().is_empty();
            let bubble = if thinking {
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
                    )
            } else {
                let text = if message.text.is_empty() && self.chat.streaming {
                    "正在回复…".to_owned()
                } else {
                    message.text.clone()
                };
                if message.role == Role::Assistant && !message.text.is_empty() {
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(13.))
                        .text_color(theme.foreground)
                        .child(
                            TextView::markdown(
                                gpui_kit::ElementId::named_usize("employee-chat-md", index),
                                text,
                            )
                            .selectable(true)
                            .scrollable(false)
                            .w_full()
                            .text_size(px(13.))
                            .text_color(theme.foreground),
                        )
                } else {
                    v_flex()
                        .text_size(px(13.))
                        .text_color(theme.foreground)
                        .child(text)
                }
            };
            scroll = scroll.child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .mb_3()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(label.to_owned()),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .rounded(px(8.))
                            .bg(theme.muted.alpha(0.42))
                            .p_2()
                            .child(bubble),
                    ),
            );
        }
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
                            .child(format!("需要确认 · {}", approval.tool)),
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

    pub(super) fn chat_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.chat.input.clone()?;
        let voice = self.chat.voice.clone()?;
        let theme = cx.theme();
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
            .items_center()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&input).appearance(false).suffix(voice.clone())),
            );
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
        Some(column.child(row).into_any_element())
    }
}
