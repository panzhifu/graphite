mod approval;
mod collaboration;
mod controls;
pub(crate) mod developer_tool;
mod runtime;
mod tool_form;
mod tool_form_args;
#[cfg(feature = "workflow")]
mod workflow_executors;
#[cfg(feature = "workflow")]
mod workflow_panel;
#[cfg(feature = "workflow")]
mod workflow_tools;
pub(crate) mod worktree_tool;

use super::{AppState, Workspace};
use approval::Activity;
use collaboration::{Mode, Streams};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable, ScrollHandle, Task, Window,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_agent_core::{
    AgentError, AgentStreamEvent, CancellationToken, ModelProviderConfig, Session, SessionId,
    SessionStore,
};
use pg_canvas_ui::voice::{VoiceInput, VoiceInputEvent, voice_panel};
use pg_model::DocumentId;
#[cfg(feature = "workflow")]
use pg_workflow::WorkflowHost;
use runtime::Event;
#[cfg(feature = "workflow")]
use std::sync::{Arc, Mutex};

pub(crate) fn voice_credential_key() -> &'static str {
    "graphite://voice/cloud"
}

/// Credential key for an AI provider. DeepSeek keeps its legacy key so saved
/// secrets survive the provider expansion.
pub(crate) fn ai_credential_key(provider: &str) -> String {
    match provider {
        pg_config::AI_PROVIDER_DEEPSEEK => "graphite://agent/deepseek".into(),
        other => format!("graphite://agent/{other}"),
    }
}

pub(super) struct Panel {
    target: Entity<AppState>,
    document: DocumentId,
    version: u64,
    input: Entity<InputState>,
    voice: Entity<VoiceInput>,
    tool_form: Option<tool_form::ToolForm>,
    lines: Vec<String>,
    scroll: ScrollHandle,
    session: Session,
    history: Vec<SessionId>,
    config: Option<ModelProviderConfig>,
    settings: Option<Entity<InputState>>,
    mode: Mode,
    streams: Streams,
    streaming: bool,
    task: Option<Task<()>>,
    activity: Activity,
    #[cfg(feature = "workflow")]
    workflow_host: Arc<WorkflowHost>,
    #[cfg(feature = "workflow")]
    workflow_services: Arc<Mutex<workflow_executors::WorkflowServices>>,
    #[cfg(feature = "workflow")]
    workflow_runs: Vec<workflow_panel::WorkflowRunView>,
    #[cfg(feature = "workflow")]
    workflow_selected: Option<String>,
    #[cfg(feature = "workflow")]
    workflow_events: Vec<serde_json::Value>,
}

impl Panel {
    fn matches(&self, state: &Entity<AppState>, cx: &Context<Workspace>) -> bool {
        let current = state.read(cx);
        self.target == *state
            && !current.show_welcome
            && !current.tabs.is_empty()
            && current.engine.document().id == self.document
    }

    fn finish(&mut self, message: String) {
        self.lines.push(message);
        self.streaming = false;
        self.streams = Streams::default();
        self.activity.stop();
        self.scroll.scroll_to_bottom();
    }

    #[cfg(feature = "workflow")]
    fn reset_workflows(&mut self, cx: &mut Context<Workspace>) {
        self.workflow_selected = None;
        self.workflow_events.clear();
        self.workflow_runs.clear();
        match workflow_executors::create_workflow_host() {
            Ok((host, services)) => {
                self.workflow_services = services;
                // Never let a cancelled worker pick up the next turn's services.
                let previous = std::mem::replace(&mut self.workflow_host, host);
                cx.background_executor()
                    .spawn(async move {
                        previous.cancel_all();
                    })
                    .detach();
            }
            Err(error) => self.lines.push(format!("工作流重置失败 · {error}")),
        }
    }

    fn interrupt(&mut self, message: &str, _cx: &mut Context<Workspace>) {
        self.finish(message.into());
        self.task = None;
        #[cfg(feature = "workflow")]
        self.reset_workflows(_cx);
    }

    fn reset_tool_form(&mut self, window: &mut Window, cx: &mut Context<Workspace>) {
        let Some(form) = self.tool_form.as_mut() else {
            return;
        };
        let plugin_tools = self.target.read(cx).plugins().agent_tools();
        form.reset(runtime::tool_specs(plugin_tools, self.document), window, cx);
        self.input
            .update(cx, |field, cx| field.set_value("", window, cx));
    }
}

impl Workspace {
    pub(crate) fn toggle_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.agent.take().is_some() {
            self.canvas_focus_handle(cx).focus(window, cx);
        } else {
            use pg_config::ConfigStore as _;
            if let Ok(config) = pg_config::FileConfigStore::with_default_directory().load() {
                self.config.ai = config.ai;
                self.config.voice = config.voice;
            }
            let ai = self.config.ai.clone();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入消息…"));
            let voice = cx.new(|cx| VoiceInput::new(self.config.voice.clone(), None, cx));
            let voice_task = cx.read_credentials(voice_credential_key());
            let voice_for_key = voice.clone();
            cx.spawn(async move |weak, cx| {
                if let Ok(Some((_, bytes))) = voice_task.await {
                    let key = String::from_utf8_lossy(&bytes).into_owned();
                    let _ = weak.update(cx, |w, cx| {
                        let config = w.config.voice.clone();
                        voice_for_key.update(cx, |voice, cx| {
                            voice.set_config(config, Some(key), cx);
                            cx.notify();
                        });
                    });
                }
            })
            .detach();
            cx.subscribe_in(
                &voice,
                window,
                |this, _, event: &VoiceInputEvent, window, cx| {
                    if let Some(panel) = &mut this.agent {
                        match event {
                            VoiceInputEvent::Transcript(text) => {
                                let current = panel.input.read(cx).value().to_string();
                                let next = if current.trim().is_empty() {
                                    text.clone()
                                } else {
                                    format!("{} {}", current.trim_end(), text)
                                };
                                panel
                                    .input
                                    .update(cx, |input, cx| input.set_value(next, window, cx));
                                panel.input.focus_handle(cx).focus(window, cx);
                            }
                            VoiceInputEvent::Error(error) => {
                                panel.lines.push(format!("语音输入失败 · {error}"));
                            }
                        }
                        cx.notify();
                    }
                },
            )
            .detach();
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.send_agent(window, cx);
                }
            })
            .detach();
            input.focus_handle(cx).focus(window, cx);
            #[cfg(feature = "workflow")]
            let (workflow_host, workflow_services) =
                match workflow_executors::create_workflow_host() {
                    Ok(host) => host,
                    Err(error) => {
                        self.error = Some(crate::ui_error::UiError::from(
                            pg_error::AppError::from(error),
                        ));
                        cx.notify();
                        return;
                    }
                };
            let plugin_tools = self.state.read(cx).plugins().agent_tools();
            let form = tool_form::ToolForm::new(
                runtime::tool_specs(plugin_tools, self.state.read(cx).engine.document().id),
                window,
                cx,
            );
            self.agent = Some(Panel {
                target: self.state.clone(),
                document: self.state.read(cx).engine.document().id,
                version: self.state.read(cx).engine.change_count(),
                input,
                voice,
                tool_form: Some(form),
                lines: vec![],
                scroll: ScrollHandle::new(),
                session: Session::new(SessionId::generate()),
                history: vec![],
                config: Some(ModelProviderConfig {
                    provider: ai.provider.clone(),
                    api: ai.api.clone(),
                    api_key: None,
                    base_url: ai.base_url.clone(),
                    model: ai.model.clone(),
                }),
                settings: None,
                mode: Mode::default(),
                streams: Streams::default(),
                streaming: false,
                task: None,
                activity: Activity::default(),
                #[cfg(feature = "workflow")]
                workflow_host,
                #[cfg(feature = "workflow")]
                workflow_services,
                #[cfg(feature = "workflow")]
                workflow_runs: vec![],
                #[cfg(feature = "workflow")]
                workflow_selected: None,
                #[cfg(feature = "workflow")]
                workflow_events: vec![],
            });
            self.restore_agent(None, window, cx);
        }
        cx.notify();
    }

    pub(super) fn check_agent_target(&mut self, cx: &mut Context<Self>) {
        if self
            .agent
            .as_ref()
            .is_some_and(|p| !p.matches(&self.state, cx))
        {
            self.agent = None;
            cx.notify();
        }
    }

    fn active_panel(
        &mut self,
        token: &CancellationToken,
        cx: &mut Context<Self>,
    ) -> Option<&mut Panel> {
        self.check_agent_target(cx);
        self.agent
            .as_mut()
            .filter(|panel| panel.activity.accepts(token))
    }

    fn idle_panel(&mut self, cx: &mut Context<Self>) -> Option<&mut Panel> {
        self.check_agent_target(cx);
        self.agent
            .as_mut()
            .filter(|panel| !panel.activity.is_active())
    }

    fn send_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        let Some(panel) = self.agent.as_mut() else {
            return;
        };
        let input = panel.input.read(cx).value().trim().to_owned();
        if panel.activity.is_active() || panel.settings.is_some() || input.is_empty() {
            return;
        }
        let state = self.state.read(cx);
        let snapshot = state.engine.document().clone();
        panel.version = snapshot.change_count();
        let center = state.camera.center;
        let plugin_tools = state.plugins().agent_tools();
        panel
            .input
            .update(cx, |field, cx| field.set_value("", window, cx));
        let turn = runtime::Turn {
            config: panel.config.clone(),
            mode: std::mem::take(&mut panel.mode),
            permission_mode: self.config.ai.permission_mode.clone(),
            max_steps: self.config.ai.max_steps,
            context_max_events: self.config.ai.context_max_events,
            context_max_chars: self.config.ai.context_max_chars,
            context_keep_recent: self.config.ai.context_keep_recent,
            plugin_tools,
            #[cfg(feature = "workflow")]
            workflow_host: Some(panel.workflow_host.clone()),
            #[cfg(feature = "workflow")]
            workflow_services: Some(panel.workflow_services.clone()),
        };
        panel
            .lines
            .push(format!("你 · {}{input}", turn.mode.prefix()));
        panel.scroll.scroll_to_bottom();
        panel.streaming = false;
        let mut session = panel.session.clone();
        let token = panel.activity.begin();
        let cancel = token.clone();
        cx.notify();
        let (tx, rx) = async_channel::bounded(8);
        if let Err(error) = std::thread::Builder::new()
            .name("canvas-agent".into())
            .spawn(move || {
                let result = turn.run(input, snapshot, center, &tx, &mut session, &cancel);
                if !cancel.is_cancelled() {
                    let _ = tx.send_blocking(Event::Finished(Box::new(session), result));
                }
            })
        {
            panel.finish(format!("无法启动 Agent · {error}"));
            return;
        }
        panel.task = Some(cx.spawn(async move |weak, cx| {
            while let Ok(event) = rx.recv().await {
                if !weak
                    .update(cx, |w, cx| w.handle_agent(&token, event, cx))
                    .unwrap_or(false)
                {
                    return;
                }
            }
            let _ = weak.update(cx, |w, cx| {
                if let Some(panel) = w.active_panel(&token, cx) {
                    panel.interrupt("后台任务意外中断", cx);
                    cx.notify();
                }
            });
        }));
    }

    fn handle_agent(
        &mut self,
        token: &CancellationToken,
        event: Event,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.active_panel(token, cx) else {
            return false;
        };
        cx.notify();
        panel.activity.prune();
        match event {
            Event::Collaboration { event, skipped } => {
                panel.streaming = false;
                panel.streams.push(&mut panel.lines, event, skipped);
            }
            Event::Stream(AgentStreamEvent::ToolCall { name, arguments }) => {
                panel.streaming = false;
                panel.lines.push(format!("工具 · {name}"));
                panel.lines.push(format!("{arguments:#}"));
                if name == "canvas.undo" {
                    panel
                        .lines
                        .push("将撤销当前画布最近一步，可能包含你的编辑。".into());
                }
            }
            Event::Stream(AgentStreamEvent::ToolResult { name, ok, output }) => {
                panel.streaming = false;
                let status = if ok { "成功" } else { "失败" };
                let summary = output
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(160)
                    .collect::<String>();
                panel
                    .lines
                    .push(format!("工具结果 · {name} · {status} · {summary}"));
            }
            Event::Stream(AgentStreamEvent::TextDelta(text)) => {
                if panel.streaming
                    && let Some(last) = panel.lines.last_mut()
                {
                    last.push_str(&text)
                } else {
                    panel.lines.push(format!("Agent · {text}"));
                    panel.streaming = true;
                }
            }
            Event::Stream(AgentStreamEvent::ReasoningDelta(_)) => {}
            Event::Stream(AgentStreamEvent::TurnEnd(_)) => (),
            Event::Stream(AgentStreamEvent::WorkflowEvent { run_id, event }) => {
                panel.streaming = false;
                panel.lines.push(format!("工作流 · {run_id} · {event}"));
                // host.status takes the same lock a node may hold while awaiting
                // approval. Project the run list only after the worker finishes.
                #[cfg(feature = "workflow")]
                panel.workflow_events.push(event);
            }
            Event::Ask(request) => {
                if panel.target.read(cx).engine.change_count() != panel.version {
                    request.respond(false);
                    panel.interrupt("画布已更改，请重新发送指令。", cx);
                    return false;
                }
                panel.activity.enqueue(request);
            }
            Event::PruneApprovals => {}
            Event::Apply(edit, reply) => {
                let result = panel.target.update(cx, |state, cx| {
                    let result = edit.apply(state, panel.version).map(|_| {
                        panel.version = state.engine.change_count();
                        state.engine.document().clone()
                    });
                    cx.notify();
                    result
                });
                #[cfg(feature = "workflow")]
                if let Ok(document) = &result
                    && let Ok(mut services) = panel.workflow_services.lock()
                {
                    services.refresh_document(token, document);
                }
                let _ = reply.send(result);
            }
            Event::Finished(session, result) => {
                if panel.session.id() != session.id() {
                    panel.interrupt("会话已切换，已忽略旧结果", cx);
                    return false;
                }
                #[cfg(feature = "workflow")]
                for event in panel.workflow_events.drain(..) {
                    if let Some(id) = workflow_panel::handle_event(
                        &mut panel.workflow_runs,
                        &event,
                        &panel.workflow_host,
                    ) {
                        panel.workflow_selected = Some(id);
                    }
                }
                let changed = session.len() > panel.session.len();
                panel.session = *session;
                if !panel.session.is_empty() {
                    panel.history.retain(|id| id != panel.session.id());
                    panel.history.insert(0, panel.session.id().clone());
                }
                panel.replay();
                let message = match result {
                    Ok(()) => "本轮结束".into(),
                    Err(AgentError::Cancelled) => "已取消".into(),
                    Err(error) => format!("执行失败 · {error}"),
                };
                if changed {
                    panel.save_turn(token.clone(), message, cx);
                } else {
                    panel.finish(message);
                }
                return false;
            }
        }
        panel.scroll.scroll_to_bottom();
        panel.activity.is_active()
    }

    fn cancel_agent(
        &mut self,
        token: &CancellationToken,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.active_panel(token, cx) {
            panel.reset_tool_form(window, cx);
            panel.interrupt("已取消", cx);
            cx.notify();
        }
    }

    #[cfg(feature = "workflow")]
    fn selected_workflow_run(&self) -> Option<String> {
        let panel = self.agent.as_ref()?;
        panel
            .workflow_selected
            .clone()
            .or_else(|| panel.workflow_runs.first().map(|r| r.run_id.clone()))
    }

    #[cfg(feature = "workflow")]
    fn workflow_start(&mut self, cx: &mut Context<Self>) {
        if self.idle_panel(cx).is_none() {
            return;
        }
        let state = self.state.read(cx);
        let Some(entry) = state.selection.anchor() else {
            let Some(panel) = &mut self.agent else { return };
            panel.lines.push("请先在工作流画布中选中入口节点".into());
            panel.scroll.scroll_to_bottom();
            cx.notify();
            return;
        };
        let document = state.engine.document().clone();
        let Some(panel) = &mut self.agent else { return };
        match workflow_panel::start(
            &mut panel.workflow_runs,
            &panel.workflow_host,
            &document,
            entry,
        ) {
            Ok(run_id) => {
                panel.workflow_selected = Some(run_id.clone());
                panel.lines.push(format!("工作流 · {run_id} · 已启动"));
            }
            Err(error) => panel.lines.push(format!("工作流启动失败 · {error}")),
        }
        panel.scroll.scroll_to_bottom();
        cx.notify();
    }

    #[cfg(feature = "workflow")]
    fn workflow_step(&mut self, cx: &mut Context<Self>) {
        let Some(run_id) = self.selected_workflow_run() else {
            return;
        };
        let Some(panel) = self.idle_panel(cx) else {
            return;
        };
        match workflow_panel::step(&mut panel.workflow_runs, &panel.workflow_host, &run_id) {
            Ok(()) => panel.lines.push(format!("工作流 · {run_id} · 单步完成")),
            Err(error) => panel.lines.push(format!("工作流 · {run_id} · {error}")),
        }
        panel.scroll.scroll_to_bottom();
        cx.notify();
    }

    #[cfg(feature = "workflow")]
    fn workflow_run_to_completion(&mut self, cx: &mut Context<Self>) {
        let Some(run_id) = self.selected_workflow_run() else {
            return;
        };
        let Some(panel) = self.idle_panel(cx) else {
            return;
        };
        match workflow_panel::run_to_completion(
            &mut panel.workflow_runs,
            &panel.workflow_host,
            &run_id,
        ) {
            Ok(()) => panel
                .lines
                .push(format!("工作流 · {run_id} · 运行到底完成")),
            Err(error) => panel.lines.push(format!("工作流 · {run_id} · {error}")),
        }
        panel.scroll.scroll_to_bottom();
        cx.notify();
    }

    #[cfg(feature = "workflow")]
    fn workflow_cancel(&mut self, cx: &mut Context<Self>) {
        let Some(run_id) = self.selected_workflow_run() else {
            return;
        };
        let Some(panel) = self.idle_panel(cx) else {
            return;
        };
        match workflow_panel::cancel(&mut panel.workflow_runs, &panel.workflow_host, &run_id) {
            Ok(()) => panel.lines.push(format!("工作流 · {run_id} · 已取消")),
            Err(error) => panel.lines.push(format!("工作流 · {run_id} · {error}")),
        }
        panel.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn resolve_agent(&mut self, id: usize, allow: bool, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        let Some(panel) = &mut self.agent else { return };
        cx.notify();
        panel.activity.prune();
        let Some(request) = panel.activity.front().filter(|r| r.id == id) else {
            return;
        };
        if allow && self.state.read(cx).engine.change_count() != panel.version {
            panel.interrupt("画布已更改，请重新发送指令。", cx);
            return;
        }
        let description = format!("{} · {}", request.origin.label(), request.tool);
        if let Some(allowed) = panel.activity.resolve(id, allow) {
            panel.streaming = false;
            let decision = if allowed {
                "已允许本次调用"
            } else {
                "已拒绝"
            };
            panel.lines.push(format!("{decision} · {description}"));
            panel.scroll.scroll_to_bottom();
        }
    }

    pub(super) fn agent_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.agent.as_ref()?;
        if let Some(key) = &panel.settings {
            return Some(self.agent_settings(panel, key, cx));
        }
        let mut controls = h_flex().gap_2();
        if let Some(request) = panel.activity.front() {
            let id = request.id;
            controls = controls
                .child(
                    Button::new(("deny-agent", id))
                        .label("拒绝")
                        .on_click(cx.listener(move |w, _, _, cx| w.resolve_agent(id, false, cx))),
                )
                .child(
                    Button::new(("allow-agent", id))
                        .primary()
                        .label("允许本次调用")
                        .on_click(cx.listener(move |w, _, _, cx| w.resolve_agent(id, true, cx))),
                );
        } else if panel.activity.is_active() {
            controls = controls.child("状态 · 执行中");
        } else {
            controls = controls
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&panel.input).suffix(panel.voice.clone())),
                )
                .child(
                    Button::new("send-agent")
                        .primary()
                        .label("发送")
                        .on_click(cx.listener(|w, _, window, cx| w.send_agent(window, cx))),
                );
        }
        if let Some(token) = panel.activity.token().cloned() {
            controls =
                controls.child(Button::new("cancel-agent").label("取消").on_click(
                    cx.listener(move |w, _, window, cx| w.cancel_agent(&token, window, cx)),
                ));
        }
        Some(
            v_flex()
                .absolute()
                .top(px(48.))
                .right_2()
                .bottom(px(38.))
                .w(px(420.))
                .occlude()
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .rounded_lg()
                .shadow_lg()
                .p_3()
                .gap_2()
                .text_sm()
                .on_key_down(|_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .justify_between()
                        .child(if let Some(config) = &panel.config {
                            format!("Agent · {}", config.provider)
                        } else {
                            "Agent · 未配置".into()
                        })
                        .child(
                            Button::new("close-agent")
                                .ghost()
                                .label(if panel.activity.is_active() {
                                    "取消并关闭"
                                } else {
                                    "关闭"
                                })
                                .on_click(
                                    cx.listener(|w, _, window, cx| w.toggle_agent(window, cx)),
                                ),
                        ),
                )
                .when(
                    !panel.activity.is_active() && panel.settings.is_none(),
                    |v| {
                        let v = v
                            .child(self.agent_controls(panel, cx))
                            .child(panel.tool_form_view(cx));
                    #[cfg(feature = "workflow")]
                    let v = v.child(
                        div().id("agent-workflow").max_h(px(196.)).overflow_scroll()
                            .child(workflow_panel::view(
                                &panel.workflow_runs, panel.workflow_selected.as_deref(), cx,
                            )),
                    );
                    v
                })
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(if panel.mode == Mode::Delegate {
                            "子 Agent 将独立执行下一条任务，结果返回本会话".to_string()
                        } else if panel.mode == Mode::Collaborate {
                            "仅下一条指令启用协作。成员可并行调用模型、互发消息，只读本轮画布快照，可能增加费用。".to_string()
                        } else if let Some(config) = &panel.config {
                            format!("本会话与批准的工具结果将发送至 {}", config.provider)
                        } else {
                            "请先在「API 设置」中配置模型服务".to_string()
                        }),
                )
                .child(
                    v_flex()
                        .id("agent-log")
                        .track_scroll(&panel.scroll)
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .gap_2()
                        .children(
                            panel
                                .lines
                                .iter()
                                .map(|line| div().w_full().whitespace_normal().flex_shrink_0().child(line.clone())),
                        ),
                )
                .when_some(panel.activity.front(), |v, request| {
                    v.child(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .border_1()
                            .rounded_md()
                            .border_color(cx.theme().border)
                            .child(format!(
                                "待审批 {} 项 · 当前发起者 · {}",
                                panel.activity.len(),
                                request.origin.label()
                            ))
                            .child(format!("工具 · {}", request.tool))
                            .when(request.tool == "canvas.undo", |v| {
                                v.child("将撤销当前画布最近一步，可能包含你的编辑。")
                            })
                            .child(
                                div()
                                    .id(("approval-arguments", request.id))
                                    .max_h(px(160.))
                                    .overflow_scroll()
                                    .child(format!("参数 · {:#}", request.arguments)),
                            ),
                    )
                })
                .when_some(voice_panel(&panel.voice, cx), |v, panel| v.child(panel))
                .child(controls.flex_shrink_0())
                .into_any_element(),
        )
    }
}
