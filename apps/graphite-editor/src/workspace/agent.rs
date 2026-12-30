mod controls;
mod runtime;
pub(crate) use runtime::AgentTools;
mod tool_form;
mod tool_form_args;
#[cfg(feature = "workflow")]
mod workflow_executors;
#[cfg(feature = "workflow")]
mod workflow_panel;
#[cfg(feature = "workflow")]
mod workflow_tools;

use super::{AppState, Workspace};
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
    AgentError, AgentStreamEvent, CancellationToken, ModelProviderConfig, Session, SessionEvent,
    SessionId, SessionStore,
};
use pg_canvas_ui::scroll::floating_scrollbar;
use pg_model::DocumentId;
#[cfg(feature = "workflow")]
use pg_workflow::WorkflowHost;
use runtime::Event;
use std::sync::mpsc;
#[cfg(feature = "workflow")]
use std::sync::{Arc, Mutex};

/// Credential key for an AI provider. DeepSeek keeps its legacy key so saved
/// secrets survive the provider expansion.
pub(crate) fn ai_credential_key(provider: &str) -> String {
    match provider {
        pg_config::AI_PROVIDER_DEEPSEEK => "graphite://agent/deepseek".into(),
        other => format!("graphite://agent/{other}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AgentTaskState {
    Idle,
    Running,
    WaitingApproval,
    Cancelling,
}

impl AgentTaskState {
    fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

fn status_text(state: AgentTaskState) -> &'static str {
    match state {
        AgentTaskState::Idle => "空闲",
        AgentTaskState::Running => "执行中",
        AgentTaskState::WaitingApproval => "等待审批",
        AgentTaskState::Cancelling => "正在取消",
    }
}

pub(super) struct Panel {
    target: Entity<AppState>,
    document: DocumentId,
    version: u64,
    input: Entity<InputState>,
    tool_form: Option<tool_form::ToolForm>,
    lines: Vec<String>,
    scroll: ScrollHandle,
    session: Session,
    history: Vec<SessionId>,
    config: Option<ModelProviderConfig>,
    settings: Option<Entity<InputState>>,
    delegate: bool,
    streaming: bool,
    task: Option<Task<()>>,
    approval: Option<mpsc::Sender<bool>>,
    task_state: AgentTaskState,
    cancel: CancellationToken,
    #[cfg(feature = "workflow")]
    workflow_host: Arc<WorkflowHost>,
    #[cfg(feature = "workflow")]
    workflow_services: Arc<Mutex<workflow_executors::WorkflowServices>>,
    #[cfg(feature = "workflow")]
    workflow_runs: Vec<workflow_panel::WorkflowRunView>,
    #[cfg(feature = "workflow")]
    workflow_selected: Option<String>,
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
        self.task_state = AgentTaskState::Idle;
        self.approval = None;
    }

    fn reset_tool_form(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Workspace>) {
        let Some(form) = self.tool_form.as_mut() else {
            return;
        };
        let tools = self.target.read(cx).tools.agent();
        form.reset(runtime::tool_specs(&tools, self.document, mode), window, cx);
        self.input
            .update(cx, |field, cx| field.set_value("", window, cx));
    }
}

impl Workspace {
    pub(crate) fn toggle_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.agent.take() {
            if panel.task_state.is_active() {
                panel.cancel.cancel();
                if let Some(reply) = panel.approval {
                    let _ = reply.send(false);
                }
            }
            self.canvas_focus_handle(cx).focus(window, cx);
        } else {
            use pg_config::ConfigStore as _;
            if let Ok(config) = pg_config::FileConfigStore::with_default_directory().load() {
                self.config.ai = config.ai;
            }
            let ai = self.config.ai.clone();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入消息…"));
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
            let tools = self.state.read(cx).tools.agent();
            let form = tool_form::ToolForm::new(
                runtime::tool_specs(
                    &tools,
                    self.state.read(cx).engine.document().id,
                    &self.config.ai.permission_mode,
                ),
                window,
                cx,
            );
            self.agent = Some(Panel {
                target: self.state.clone(),
                document: self.state.read(cx).engine.document().id,
                version: self.state.read(cx).engine.change_count(),
                input,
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
                    reasoning_effort: ai.reasoning_effort_value().map(str::to_owned),
                }),
                settings: None,
                delegate: false,
                streaming: false,
                task: None,
                approval: None,
                task_state: AgentTaskState::Idle,
                cancel: CancellationToken::default(),
                #[cfg(feature = "workflow")]
                workflow_host,
                #[cfg(feature = "workflow")]
                workflow_services,
                #[cfg(feature = "workflow")]
                workflow_runs: vec![],
                #[cfg(feature = "workflow")]
                workflow_selected: None,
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
            && let Some(panel) = self.agent.take()
            && panel.task_state.is_active()
        {
            panel.cancel.cancel();
            if let Some(reply) = panel.approval {
                let _ = reply.send(false);
            }
        }
    }

    fn send_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        let Some(panel) = self.agent.as_mut() else {
            return;
        };
        let input = panel.input.read(cx).value().trim().to_owned();
        if panel.task_state.is_active() || panel.settings.is_some() || input.is_empty() {
            return;
        }
        let state = self.state.read(cx);
        let snapshot = state.engine.document().clone();
        panel.version = snapshot.change_count();
        let center = state.camera.center;
        let tools = state.tools.agent();
        panel
            .input
            .update(cx, |field, cx| field.set_value("", window, cx));
        let turn = runtime::Turn {
            config: panel.config.clone(),
            delegate: std::mem::take(&mut panel.delegate),
            permission_mode: self.config.ai.permission_mode.clone(),
            context_max_events: self.config.ai.context_max_events,
            context_max_chars: self.config.ai.context_max_chars,
            context_keep_recent: self.config.ai.context_keep_recent,
            tools,
            #[cfg(feature = "workflow")]
            workflow_host: Some(panel.workflow_host.clone()),
            #[cfg(feature = "workflow")]
            workflow_services: Some(panel.workflow_services.clone()),
        };
        panel.lines.push(format!(
            "你 · {}{input}",
            if turn.delegate {
                "委派子 Agent · "
            } else {
                ""
            }
        ));
        panel.scroll.scroll_to_bottom();
        panel.streaming = false;
        let mut session = panel.session.clone();
        let store = panel.store();
        panel.cancel = CancellationToken::default();
        let cancel = panel.cancel.clone();
        panel.task_state = AgentTaskState::Running;
        cx.notify();
        let (tx, rx) = async_channel::bounded(8);
        if let Err(error) = std::thread::Builder::new()
            .name("canvas-agent".into())
            .spawn(move || {
                let start = session.len();
                let result = turn.run(input, snapshot, center, &tx, &mut session, &cancel);
                if tx.is_closed() {
                    return;
                }
                let warning = if session.len() > start {
                    store
                        .persist(&session)
                        .err()
                        .map(|e| format!("会话保存失败 · {e}"))
                } else {
                    None
                };
                let _ = tx.send_blocking(Event::Finished(Box::new(session), result, warning));
            })
        {
            panel.finish(format!("无法启动 Agent · {error}"));
            return;
        }
        panel.watch(rx, cx);
    }
}

impl Panel {
    fn watch(&mut self, rx: async_channel::Receiver<Event>, cx: &mut Context<Workspace>) {
        self.task = Some(cx.spawn(async move |weak, cx| {
            while let Ok(event) = rx.recv().await {
                if !weak
                    .update(cx, |w, cx| w.handle_agent(event, cx))
                    .unwrap_or(false)
                {
                    return;
                }
            }
            let _ = weak.update(cx, |w, cx| {
                if let Some(panel) = &mut w.agent {
                    panel.finish("后台任务意外中断".into());
                    cx.notify();
                }
            });
        }));
    }
}
impl Workspace {
    fn handle_agent(&mut self, event: Event, cx: &mut Context<Self>) -> bool {
        self.check_agent_target(cx);
        let Some(panel) = &mut self.agent else {
            return false;
        };
        cx.notify();
        if matches!(event, Event::Ask(_))
            && (panel.cancel.is_cancelled()
                || self.state.read(cx).engine.change_count() != panel.version)
        {
            panel.finish("画布已更改，请重新发送指令。".into());
            return false;
        }
        match event {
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
            Event::Stream(AgentStreamEvent::ToolProgress { name, progress }) => {
                panel
                    .lines
                    .push(format!("工具进度 · {name} · {}", progress.render_text()));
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
            Event::Stream(AgentStreamEvent::InterjectionsDelivered { .. }) => {}
            Event::Stream(AgentStreamEvent::TurnEnd(_)) => (),
            Event::Stream(AgentStreamEvent::WorkflowEvent { run_id, event }) => {
                #[cfg(feature = "workflow")]
                {
                    if let Some(id) = workflow_panel::handle_event(&mut panel.workflow_runs, &event)
                    {
                        panel.workflow_selected = Some(id);
                    }
                }
                panel.lines.push(format!("工作流 · {run_id} · {event}"));
            }
            Event::Ask(reply) => {
                panel.approval = Some(reply);
                panel.task_state = AgentTaskState::WaitingApproval;
            }
            Event::Apply(edit, reply) => {
                let result = self.state.update(cx, |state, cx| {
                    let result = edit.apply(state, panel.version).map(|_| {
                        panel.version = state.engine.change_count();
                        state.engine.document().clone()
                    });
                    cx.notify();
                    result
                });
                let _ = reply.send(result);
            }
            #[cfg(feature = "workflow")]
            Event::WorkflowFinished(runs, result) => {
                panel.workflow_runs = runs;
                if panel.cancel.is_cancelled() {
                    panel.workflow_host.cancel_all();
                }
                workflow_panel::reconcile(&mut panel.workflow_runs, &panel.workflow_host);
                panel.finish(result.unwrap_or_else(|_| "工作流操作失败".into()));
            }
            Event::Finished(session, result, warning) => {
                #[cfg(feature = "workflow")]
                if panel.cancel.is_cancelled() {
                    panel.workflow_host.cancel_all();
                }
                #[cfg(feature = "workflow")]
                workflow_panel::reconcile(&mut panel.workflow_runs, &panel.workflow_host);
                panel.session = *session;
                if !panel.session.is_empty() {
                    panel.history.retain(|id| id != panel.session.id());
                    panel.history.insert(0, panel.session.id().clone());
                }
                panel.replay();
                panel.finish(match result {
                    Ok(()) => "本轮结束".into(),
                    Err(AgentError::Cancelled) => "已取消".into(),
                    Err(error) => format!("执行失败 · {error}"),
                });
                if let Some(message) = warning {
                    panel.lines.push(message);
                }
            }
        }
        panel.scroll.scroll_to_bottom();
        panel.task_state.is_active()
    }

    fn cancel_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        if let Some(panel) = &mut self.agent
            && panel.task_state.is_active()
        {
            panel.cancel.cancel();
            if let Some(reply) = panel.approval.take() {
                let _ = reply.send(false);
            }
            panel.reset_tool_form(&self.config.ai.permission_mode, window, cx);

            panel.lines.push("已请求取消当前任务".into());
            panel.task_state = AgentTaskState::Cancelling;
            panel.scroll.scroll_to_bottom();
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
        self.check_agent_target(cx);
        if self.agent.as_ref().is_none_or(|p| p.task_state.is_active()) {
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
        self.advance_workflow(false, cx);
    }
    #[cfg(feature = "workflow")]
    fn workflow_run_to_completion(&mut self, cx: &mut Context<Self>) {
        self.advance_workflow(true, cx);
    }
    #[cfg(feature = "workflow")]
    fn advance_workflow(&mut self, complete: bool, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        let Some(id) = self.selected_workflow_run() else {
            return;
        };
        let Some(panel) = self.agent.as_mut().filter(|p| !p.task_state.is_active()) else {
            return;
        };
        let state = self.state.read(cx);
        let snapshot = state.engine.document().clone();
        panel.version = snapshot.change_count();
        panel.cancel = CancellationToken::default();
        let (events, rx) = async_channel::bounded(8);
        let host = panel.workflow_host.clone();
        let services = panel.workflow_services.clone();
        let run = Arc::new(runtime::Run {
            document: panel.document,
            snapshot: Mutex::new(snapshot),
            child: None,
            cancel: panel.cancel.clone(),
            events: events.clone(),
            workflow_host: Some(host.clone()),
            tools: state.tools.agent(),
            mode: runtime::permission_mode(&self.config.ai.permission_mode),
        });
        let config = panel.config.clone();
        let mut runs = panel.workflow_runs.clone();
        panel.task_state = AgentTaskState::Running;
        if std::thread::Builder::new()
            .name("canvas-workflow".into())
            .spawn(move || {
                let result = (|| -> pg_agent_core::AgentResult<String> {
                    run.tools.bind(&run)?;
                    if matches!(
                        run.mode,
                        pg_agent_core::PermissionMode::Deny
                            | pg_agent_core::PermissionMode::Readonly
                    ) || !host
                        .status(&id)
                        .is_ok_and(|state| state.document == run.document)
                    {
                        return Err(AgentError::Cancelled);
                    }
                    let model = config
                        .map(ModelProviderConfig::into_adapter)
                        .transpose()?
                        .map(Arc::from);
                    workflow_executors::configure_services(&services, &run, model)?;
                    let advance = if complete {
                        workflow_panel::run_to_completion
                    } else {
                        workflow_panel::step
                    };
                    advance(&mut runs, &host, &id)
                        .map_err(|_| AgentError::InvalidEvent("工作流执行失败".into()))?;
                    Ok(format!("工作流 · {id} · 操作完成"))
                })();
                drop(run);
                let _ = events.send_blocking(Event::WorkflowFinished(runs, result));
            })
            .is_err()
        {
            panel.finish("工作流线程启动失败".into());
        } else {
            panel.watch(rx, cx);
        }
        cx.notify();
    }

    #[cfg(feature = "workflow")]
    fn workflow_cancel(&mut self, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        if self.agent.as_ref().is_none_or(|p| p.task_state.is_active()) {
            return;
        }
        let Some(run_id) = self.selected_workflow_run() else {
            return;
        };
        let Some(panel) = &mut self.agent else { return };
        match workflow_panel::cancel(&mut panel.workflow_runs, &panel.workflow_host, &run_id) {
            Ok(()) => panel.lines.push(format!("工作流 · {run_id} · 已取消")),
            Err(error) => panel.lines.push(format!("工作流 · {run_id} · {error}")),
        }
        panel.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn resolve_agent(&mut self, allow: bool, cx: &mut Context<Self>) {
        self.check_agent_target(cx);
        if let Some(panel) = &mut self.agent
            && let Some(reply) = panel.approval.take()
        {
            if allow && self.state.read(cx).engine.change_count() != panel.version {
                panel.lines.push("画布已更改，请重新发送指令。".into());
                let _ = reply.send(false);
                cx.notify();
                return;
            }
            if reply.send(allow).is_err() {
                panel.lines.push("审批已失效".into());
                cx.notify();
                return;
            }
            panel.lines.push(
                if allow {
                    "已允许本次调用"
                } else {
                    "已拒绝"
                }
                .into(),
            );
            if panel.task_state == AgentTaskState::WaitingApproval {
                panel.task_state = AgentTaskState::Running;
            }
            cx.notify();
        }
    }

    pub(super) fn agent_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.agent.as_ref()?;
        if let Some(key) = &panel.settings {
            return Some(self.agent_settings(panel, key, cx));
        }
        let mut controls = h_flex().gap_2();
        if panel.approval.is_some() {
            controls = controls
                .child(
                    Button::new("deny-agent")
                        .label("拒绝")
                        .on_click(cx.listener(|w, _, _, cx| w.resolve_agent(false, cx))),
                )
                .child(
                    Button::new("allow-agent")
                        .primary()
                        .label("允许本次调用")
                        .on_click(cx.listener(|w, _, _, cx| w.resolve_agent(true, cx))),
                );
        } else if panel.task_state.is_active() {
            controls = controls.child(format!("状态 · {}", status_text(panel.task_state)));
        } else {
            controls = controls
                .child(div().flex_1().child(Input::new(&panel.input)))
                .child(
                    Button::new("send-agent")
                        .primary()
                        .label("发送")
                        .on_click(cx.listener(|w, _, window, cx| w.send_agent(window, cx))),
                );
        }
        if panel.task_state.is_active() {
            controls = controls.child(
                Button::new("cancel-agent")
                    .label("取消")
                    .on_click(cx.listener(|w, _, window, cx| w.cancel_agent(window, cx))),
            );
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
                                .label(if panel.task_state.is_active() {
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
                    !panel.task_state.is_active() && panel.settings.is_none(),
                    |v| {
                        v.child(self.agent_controls(panel, cx))
                            .child(panel.tool_form_view(cx))
                    },
                )
                .when(
                    cfg!(feature = "workflow") && !panel.task_state.is_active(),
                    |v| {
                        #[cfg(feature = "workflow")]
                        {
                            v.child(workflow_panel::view(
                                &panel.workflow_runs,
                                panel.workflow_selected.as_deref(),
                                cx,
                            ))
                        }
                        #[cfg(not(feature = "workflow"))]
                        {
                            v
                        }
                    },
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(if panel.delegate {
                            "子 Agent 将独立执行下一条任务，结果返回本会话".to_string()
                        } else if let Some(config) = &panel.config {
                            format!("本会话与批准的工具结果将发送至 {}", config.provider)
                        } else {
                            "请先在「API 设置」中配置模型服务".to_string()
                        }),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(
                            v_flex()
                                .id("agent-log")
                                .track_scroll(&panel.scroll)
                                .size_full()
                                .overflow_y_scroll()
                                .gap_2()
                                .children(
                                    panel
                                        .lines
                                        .iter()
                                        .map(|line| div().flex_shrink_0().child(line.clone())),
                                ),
                        )
                        .child(floating_scrollbar(&panel.scroll, cx)),
                )
                .child(controls)
                .into_any_element(),
        )
    }
}
