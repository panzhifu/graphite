//! Employee conversation panel: left result history and composer under the
//! focused employee. Uses the configured AI provider; voice input reuses the
//! shared component.

mod approval;
mod backend;
mod context_meter;
mod context_window;
mod events;
mod history;
mod images;
mod interjection;
mod message_panel;
mod messages;
mod peer;
pub(super) mod prompt;
mod render;
mod scroll;
mod session;
mod slash_menu;
mod stats;
mod timeline;
mod tool_render;
#[cfg(test)]
mod tool_search_eval_tests;
mod tool_view;
mod tools;
mod voice_shortcut;

use super::EmployeeView;
use approval::{
    ChatEvent, ChatMessage, ChatTarget, PendingApproval, Role, VOICE_CREDENTIAL_KEY,
    ai_credential_key,
};
pub(super) use context_window::ContextWindowCache;
use gpui_kit::{
    Context, Entity, Focusable as _, ScrollHandle, Task, Window,
    component::input::{InputEvent, TextareaState},
    prelude::*,
};
use history::InputHistory;
use images::ChatImage;
pub(crate) use peer::{BusyRegistry, WorkerDeliveryService};
use pg_agent_core::{
    CancellationToken, ContextBudget, ContextSnapshot, InterjectionBuffer, InterjectionId,
    ModelProviderConfig, Session, SessionId,
};
use pg_canvas_ui::voice::{VoiceInput, VoiceInputEvent, compose_transcript, set_voice_input_value};
use pg_notify::NotificationSink as _;

struct PendingInterjection {
    id: InterjectionId,
    attachments: Vec<ChatImage>,
}

pub(super) struct ChatState {
    visible: bool,
    target: Option<ChatTarget>,
    input: Option<Entity<TextareaState>>,
    voice: Option<Entity<VoiceInput>>,
    voice_base: Option<String>,
    messages: Vec<ChatMessage>,
    streaming: bool,
    cancel: CancellationToken,
    task: Option<Task<()>>,
    error: Option<String>,
    session: Session,
    generation: u64,
    scroll: ScrollHandle,
    approval: Option<PendingApproval>,
    form: Option<approval::PendingForm>,
    history: InputHistory,
    attachments: Vec<ChatImage>,
    interjections: InterjectionBuffer,
    pending_interjections: Vec<PendingInterjection>,
    context_open: bool,
    expanded_tools: std::collections::HashSet<(usize, usize)>,
    message_entries: Vec<crate::company_workbench::message_bus::MessageRecord>,
    /// Ignore peer messages with ids at or below this value for this session.
    message_floor_id: i64,
    /// Whether incoming agent updates should keep the timeline pinned to the bottom.
    follow_bottom: bool,
    /// Shortcut-triggered recording auto-sends the final transcript.
    voice_auto_send: bool,
    /// Whether the reply to the current user message should be spoken.
    speak_reply: bool,
    /// Bounded number of newest timeline entries rendered at once.
    visible_limit: usize,
    /// Tool groups the user explicitly expanded to show all steps.
    expanded_tool_groups: std::collections::HashSet<usize>,
    /// Cached derived timeline, rebuilt only when its inputs change.
    timeline_cache: Vec<timeline::TimelineEntry>,
    timeline_key: Option<timeline::TimelineKey>,
    /// Cached session metrics; recomputed after a completed/loaded session.
    metrics_dirty: bool,
    cached_snapshot: Option<ContextSnapshot>,
    cached_stats: stats::ChatStats,
    /// Coalesces streaming text updates into one repaint per frame budget.
    stream_notify_scheduled: bool,
    /// Session JSONL is loading in the background.
    loading_session: bool,
    session_request: u64,
    /// Commands available to the selected employee for the `/` composer menu.
    slash_catalog: pg_slash::SlashCatalog,
    slash_menu: pg_slash::SlashMenuState,
}
impl Default for ChatState {
    fn default() -> Self {
        Self {
            visible: false,
            target: None,
            input: None,
            voice: None,
            voice_base: None,
            messages: Vec::new(),
            streaming: false,
            cancel: CancellationToken::default(),
            task: None,
            error: None,
            session: Session::new(SessionId::generate()),
            generation: 0,
            scroll: ScrollHandle::new(),
            approval: None,
            form: None,
            history: InputHistory::default(),
            attachments: Vec::new(),
            interjections: InterjectionBuffer::new(),
            pending_interjections: Vec::new(),
            context_open: false,
            expanded_tools: std::collections::HashSet::new(),
            message_entries: Vec::new(),
            message_floor_id: 0,
            follow_bottom: true,
            voice_auto_send: false,
            speak_reply: false,
            visible_limit: 24,
            expanded_tool_groups: std::collections::HashSet::new(),
            timeline_cache: Vec::new(),
            timeline_key: None,
            metrics_dirty: true,
            cached_snapshot: None,
            cached_stats: stats::ChatStats::default(),
            stream_notify_scheduled: false,
            loading_session: false,
            session_request: 0,
            slash_catalog: pg_slash::SlashCatalog::new(),
            slash_menu: pg_slash::SlashMenuState::new(),
        }
    }
}
impl ChatState {
    pub(super) fn active(&self) -> bool {
        self.target.is_some() && self.visible
    }

    pub(super) fn invalidate_metrics(&mut self) {
        self.metrics_dirty = true;
    }
}
impl EmployeeView {
    pub(super) fn open_chat(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(person) = self.employees.get(index).cloned() else {
            return;
        };
        self.task_panel = None;
        let target = ChatTarget {
            id: person.id.clone(),
            name: person.name.clone(),
            title: person.title.clone(),
            department: person.department.clone(),
            role_ids: person.role_ids.clone(),
            skills: person.skills.clone(),
        };
        if self
            .chat
            .target
            .as_ref()
            .is_some_and(|current| current.id == target.id)
        {
            self.chat.target = Some(target);
            self.chat.visible = true;
            if let Some(input) = &self.chat.input {
                input.focus_handle(cx).focus(window, cx);
            }
            cx.notify();
            return;
        }
        // Switching to another employee is an explicit chat switch: cancel the
        // previous turn so a slow/hidden in-flight reply never blocks opening
        // the selected employee's conversation.
        if let Some(voice) = &self.chat.voice
            && voice.read(cx).is_active(cx)
        {
            voice.update(cx, |voice, cx| voice.cancel(cx));
        }
        if let Some(old) = self.chat.target.as_ref() {
            self.speech.fail_turn(&old.id);
        }
        self.stop_speech_output();
        self.chat.cancel.cancel();
        self.chat = ChatState::default();
        self.chat.visible = true;
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(format!("给「{}」发消息…", person.name))
                .auto_grow(1, 8)
                .submit_on_enter(true)
        });
        cx.subscribe_in(
            &input,
            window,
            |view, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    if !view.confirm_slash_menu(window, cx) {
                        view.send_chat(window, cx);
                    }
                }
                InputEvent::Change => {
                    view.chat.history.reset_browse();
                    view.update_slash_menu_from_input(cx);
                    cx.notify();
                }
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
                    VoiceInputEvent::Started => {
                        if let Some(input) = &view.chat.input {
                            view.chat.voice_base = Some(input.read(cx).value().to_string());
                        }
                    }
                    VoiceInputEvent::Partial(text) => {
                        if !view.chat.voice_auto_send
                            && let Some(input) = &view.chat.input
                        {
                            let base = view.chat.voice_base.clone().unwrap_or_default();
                            let next = compose_transcript(&base, text);
                            input.update(cx, |input, cx| {
                                set_voice_input_value(input, next, window, cx)
                            });
                        }
                    }
                    VoiceInputEvent::Transcript(text) => {
                        if view.chat.voice_auto_send {
                            view.chat.voice_auto_send = false;
                            view.chat.voice_base = None;
                            if let Some(input) = &view.chat.input {
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                            }
                            let text = text.trim().to_owned();
                            if !text.is_empty() {
                                view.chat.speak_reply = true;
                                if let Some(target) = view.chat.target.as_ref() {
                                    view.speech.set_speak(&target.id, true);
                                }
                                view.stop_speech_output();
                                if view.chat.streaming {
                                    view.send_interjection(text, Vec::new(), cx);
                                } else {
                                    view.begin_chat_turn(text, Vec::new(), None, cx);
                                }
                            }
                        } else if let Some(input) = &view.chat.input {
                            let base = view
                                .chat
                                .voice_base
                                .take()
                                .unwrap_or_else(|| input.read(cx).value().to_string());
                            let next = compose_transcript(&base, text);
                            input.update(cx, |input, cx| {
                                set_voice_input_value(input, next, window, cx)
                            });
                            input.focus_handle(cx).focus(window, cx);
                        }
                    }
                    VoiceInputEvent::Cancelled => {
                        view.chat.voice_auto_send = false;
                        if let (Some(input), Some(base)) =
                            (&view.chat.input, view.chat.voice_base.take())
                        {
                            input.update(cx, |input, cx| {
                                set_voice_input_value(input, base, window, cx)
                            });
                        }
                    }
                    VoiceInputEvent::Error(error) => {
                        let auto = view.chat.voice_auto_send;
                        view.chat.voice_auto_send = false;
                        if let (Some(input), Some(base)) =
                            (&view.chat.input, view.chat.voice_base.take())
                        {
                            input.update(cx, |input, cx| {
                                set_voice_input_value(input, base, window, cx)
                            });
                        }
                        if auto {
                            view.notifications.notify(
                                pg_notify::Notification::new("语音输入失败", error)
                                    .with_level(pg_notify::NotificationLevel::Warning),
                            );
                        } else {
                            view.chat.error = Some(format!("语音输入失败 · {error}"));
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
        let target_id = target.id.clone();
        self.chat.target = Some(target);
        self.chat.input = Some(input.clone());
        self.chat.voice = Some(voice);
        self.reload_slash_catalog(cx);
        self.load_chat_session_async(&target_id, cx);
        self.force_chat_bottom();
        self.mark_employee_messages_read(&target_id, cx);
        self.sync_agent_tasks_for_selected(cx);
        input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Leaving the focused character view hides the chat panel but keeps an
    /// in-flight reply running; only the explicit cancel button aborts it.
    pub(super) fn detach_chat(&mut self, cx: &mut Context<Self>) {
        if self.chat.visible {
            if let Some(voice) = &self.chat.voice
                && voice.read(cx).is_active(cx)
            {
                voice.update(cx, |voice, cx| voice.cancel(cx));
            }
            if let Some(target) = self.chat.target.as_ref() {
                self.speech.fail_turn(&target.id);
            }
            self.stop_speech_output();
            self.chat.visible = false;
            cx.notify();
        }
    }

    pub(super) fn close_context_panel(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.chat.context_open {
            return false;
        }
        self.chat.context_open = false;
        cx.notify();
        true
    }

    pub(super) fn send_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.loading_session {
            return;
        }
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let Some(target) = self.chat.target.clone() else {
            return;
        };
        let raw_text = input.read(cx).value().trim().to_owned();
        let slash_command = if raw_text.starts_with('/') {
            match self.resolve_slash_send(&target.id, &raw_text) {
                Ok(command) => command,
                Err(error) => {
                    self.chat.error = Some(error);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        if slash_command.is_some() && self.chat.streaming {
            self.chat.error =
                Some("回复中暂不支持使用 / 命令，请等待本轮结束或直接把内容作为插话发送。".into());
            cx.notify();
            return;
        }
        let mut text = raw_text;
        let mut attachments = std::mem::take(&mut self.chat.attachments);
        if slash_command.is_none()
            && !self.chat.streaming
            && !self.chat.interjections.is_empty()
            && let Some((mut texts, mut restored)) = self.chat.drain_unsent_interjections()
        {
            if !text.is_empty() {
                texts.push(text);
            }
            text = texts.join("\n\n");
            restored.append(&mut attachments);
            attachments = restored;
        }
        if text.is_empty() && attachments.is_empty() {
            return;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.chat.slash_menu.close();
        self.chat.speak_reply = false;
        if let Some(target) = self.chat.target.as_ref() {
            self.speech.set_speak(&target.id, false);
        }
        self.stop_speech_output();
        if !text.is_empty() {
            self.chat.history.record(&text);
        }
        if self.chat.streaming {
            self.send_interjection(text, attachments, cx);
            return;
        }
        self.begin_chat_turn(text, attachments, slash_command, cx);
    }

    fn begin_chat_turn(
        &mut self,
        text: String,
        attachments: Vec<ChatImage>,
        command: Option<crate::company_workbench::slash_commands::SkillPromptCommand>,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.chat.target.clone() else {
            return;
        };
        self.stop_speech_output();
        self.speech.begin_turn(&target.id, self.chat.speak_reply);
        let request_text = if text.is_empty() {
            "请查看这些图片。".to_owned()
        } else {
            text.clone()
        };
        let user_images: Vec<pg_agent_core::ModelImage> = attachments
            .iter()
            .map(|image| image.model.clone())
            .collect();
        let ai = self.config.ai.clone();
        let context_policy = self.config.context.clone();
        let selection = ai.resolve_selection(&target.id, &target.role_ids);
        let backend_kind =
            crate::company_workbench::employee_backend::resolve_kind(&selection.agent_backend);
        let backend_settings =
            crate::company_workbench::employee_backend::settings(&ai, backend_kind);
        let agent_workdir = ai.agent_workdir.clone();
        let ai_permission_mode = ai.permission_mode.clone();
        let model_label = selection.model.clone();
        let model = selection.model;
        let reasoning_effort = selection.reasoning_effort;
        self.chat.context_open = false;
        let provider = ai.provider.clone();
        let needs_key =
            !backend_kind.is_external() && pg_config::ai_requires_api_key(&provider, &ai.base_url);
        let credential_key = ai_credential_key(&provider);
        let credential_task = needs_key.then(|| cx.read_credentials(&credential_key));
        self.chat.error = None;
        let skill_invocations = command
            .iter()
            .map(|skill| approval::ChatSkillInvocation {
                command: crate::company_workbench::slash_commands::SKILL_COMMAND.into(),
                skill_id: skill.skill_id.clone(),
                title: skill.title.clone(),
            })
            .collect();
        self.chat.messages.push(ChatMessage {
            role: Role::User,
            text: text.clone(),
            reasoning: String::new(),
            images: attachments,
            peer_from: None,
            tools: Vec::new(),
            skills: skill_invocations,
            at: approval::now_secs(),
            pending: false,
        });
        self.chat.messages.push(ChatMessage {
            role: Role::Assistant,
            text: String::new(),
            reasoning: String::new(),
            images: Vec::new(),
            peer_from: None,
            tools: Vec::new(),
            skills: Vec::new(),
            at: approval::now_secs(),
            pending: false,
        });
        self.chat.expanded_tools.clear();
        self.chat.streaming = true;
        self.chat.generation = self.chat.generation.wrapping_add(1);
        let generation = self.chat.generation;
        self.force_chat_bottom();
        self.chat.cancel = CancellationToken::default();
        let cancel = self.chat.cancel.clone();
        let session = self.chat.session.clone();
        let budget = ContextBudget::new(
            ai.context_max_events,
            ai.context_max_chars,
            ai.context_keep_recent,
        );
        let context_windows = self.context_windows.clone();
        let busy = self.chat_busy.clone();
        let interjections = self.chat.interjections.clone();
        let mcp = self.mcp.clone();
        let command_event = command.as_ref().map(|skill| skill.session_event());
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
                model,
                reasoning_effort,
            };
            let (tx, rx) = async_channel::unbounded::<ChatEvent>();
            let thread = std::thread::Builder::new()
                .name("employee-chat".into())
                .spawn(move || {
                    let busy_guard = match busy.try_enter_user(&target.id, cancel.clone()) {
                        Ok(guard) => guard,
                        Err(error) => {
                            let _ = tx.send_blocking(ChatEvent::Failed(error));
                            return;
                        }
                    };
                    crate::company_workbench::message_bus::reset_employee_auto_turns(
                        &pg_config::FileConfigStore::default_directory(),
                        &target.id,
                    );
                    let mut optimistic = session.clone();
                    session::append_user_event(&mut optimistic, &request_text, &user_images);
                    if let Some(event) = &command_event {
                        optimistic.append(event.clone());
                    }
                    let _ = session::save(&target.id, &optimistic);
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                        || -> Result<
                            (Session, pg_agent_core::AgentResult<pg_agent_core::TurnEndReason>, Option<String>),
                            String,
                        > {
                            backend::run_chat_turn(backend::ChatTurnInput {
                                target,
                                session,
                                request_text,
                                user_images,
                                command_event,
                                config,
                                model_label,
                                backend_kind,
                                backend_settings,
                                agent_workdir,
                                permission_mode: ai_permission_mode,
                                context_policy,
                                budget,
                                context_windows,
                                interjections,
                                mcp,
                                tx: tx.clone(),
                                cancel,
                            })
                        },
                    ));
                    // Release the employee before reporting the end so the next
                    // turn can start immediately after a queued follow-up.
                    drop(busy_guard);
                    match outcome {
                        Ok(Ok((local, result, save_error))) => {
                            let _ = tx.send_blocking(ChatEvent::Finished(
                                Box::new(local),
                                result,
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
}
