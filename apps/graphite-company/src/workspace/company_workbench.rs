//! Workspace overlay. Keep the task aggregate and all decisions behind the host.
use super::Workspace;
use crate::company_workbench::{
    document_adapter::{DocumentWorkbenchService, default_document_transform},
    host::{CompanyWorkbenchHost, RosterReviewerAuthority},
    ledger::TaskLedger,
    model::{EmployeeId, ReviewOutcome, TaskId, TaskStatus},
    roster_adapter::{TomlRoster, roster_authority},
    sqlite_task_repository::SqliteTaskRepository,
    task::Task,
    workspace_canvas_engines::CachedWorkspaceCanvasEngines,
};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, Focusable, Window,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use graphite_company_model::CanvasRef;
use pg_config::ConfigStore;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::CommandEngine;

type Host = CompanyWorkbenchHost<
    SqliteTaskRepository,
    CachedWorkspaceCanvasEngines,
    RosterReviewerAuthority<TomlRoster>,
>;

struct Draft {
    reference: CanvasRef,
    version: u64,
    original: String,
}

pub(super) struct Panel {
    host: Host,
    reviewer: Option<EmployeeId>,
    tasks: Vec<Task>,
    selected: Option<TaskId>,
    title: Entity<InputState>,
    comment: Entity<InputState>,
    body: Entity<TextareaState>,
    draft: Option<Draft>,
    notice: String,
}

#[derive(Clone, Copy)]
enum Operation {
    Refresh,
    Create,
    Select(TaskId),
    Ready,
    Start,
    Propose,
    Review(ReviewOutcome),
    Load(CanvasRef),
    Export(CanvasRef),
    Save,
    Discard,
}

fn invalid(text: &'static str) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, text)
}

fn status(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Proposed => "已提出",
        TaskStatus::Ready => "待开始",
        TaskStatus::InProgress => "进行中",
        TaskStatus::AwaitingDocumentReview => "待审阅",
        TaskStatus::Completed => "已完成",
        TaskStatus::Blocked => "阻塞",
        TaskStatus::Cancelled => "已取消",
    }
}

impl Panel {
    // Only the host may supply a verified session identity. Never infer it from
    // the task, the local canvas actor, or an editable reviewer field.
    fn new(
        roster: TomlRoster,
        reviewer: Option<EmployeeId>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> AppResult<Self> {
        let store = pg_config::FileConfigStore::with_default_directory();
        let dir = store
            .path()
            .parent()
            .ok_or_else(|| invalid("无法定位应用数据目录"))?
            .join("agent-company");
        std::fs::create_dir_all(&dir).map_err(|e| {
            AppError::new(ErrorCode::StorageIoError, "无法创建工作台目录").with_source(e)
        })?;
        let repository = SqliteTaskRepository::open(&dir.join("agent_company.db"))?;
        let host = CompanyWorkbenchHost::new(
            TaskLedger::new(repository),
            CachedWorkspaceCanvasEngines::new(),
            roster_authority(roster),
        );
        let tasks = host.list_tasks()?;
        Ok(Self {
            selected: tasks.first().map(Task::id),
            tasks,
            host,
            reviewer,
            title: cx.new(|cx| InputState::new(window, cx).placeholder("任务标题")),
            comment: cx.new(|cx| InputState::new(window, cx).placeholder("审阅意见（可选）")),
            body: cx.new(|cx| TextareaState::new(window, cx).placeholder("Markdown 正文")),
            draft: None,
            notice: String::new(),
        })
    }

    fn refresh_canvases(&mut self, workspace: &Workspace, cx: &Context<Workspace>) {
        self.host.engines_mut().refresh(|| {
            workspace
                .panes
                .iter()
                .filter_map(|pane| {
                    let state = pane.state.read(cx);
                    (!state.show_welcome && !state.tabs.is_empty()).then(|| {
                        CommandEngine::with_plugins(
                            state.engine.document().clone(),
                            state.engine.plugins_arc().clone(),
                        )
                    })
                })
                .collect()
        });
    }

    fn selected_task(&self) -> AppResult<&Task> {
        self.tasks
            .iter()
            .find(|task| Some(task.id()) == self.selected)
            .ok_or_else(|| invalid("请先选择任务"))
    }

    fn run(
        &mut self,
        op: Operation,
        workspace: &Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> AppResult<&'static str> {
        self.refresh_canvases(workspace, cx);
        if self.draft.is_some()
            && !matches!(
                op,
                Operation::Save | Operation::Discard | Operation::Export(_) | Operation::Refresh
            )
        {
            return Err(invalid("请先保存或放弃当前编辑"));
        }
        match op {
            Operation::Refresh => return Ok("已刷新画布与任务"),
            Operation::Discard => {
                self.draft = None;
                return Ok("已关闭编辑器");
            }
            Operation::Select(id) => {
                self.selected = Some(id);
                self.comment.update(cx, |v, cx| v.set_value("", window, cx));
                return Ok("");
            }
            Operation::Create => {
                let state = workspace.state.read(cx);
                if state.show_welcome || state.tabs.is_empty() {
                    return Err(invalid("请先打开画布"));
                }
                let refs: Vec<_> =
                    state
                        .selection
                        .ids()
                        .filter(|id| {
                            state.engine.nodes().get(*id).is_some_and(
                                crate::company_workbench::document_adapter::is_document,
                            )
                        })
                        .map(|node_id| CanvasRef {
                            canvas_id: state.engine.document().id,
                            node_id,
                        })
                        .collect();
                if refs.is_empty() {
                    return Err(invalid("请先在画布中选中文档或复合笔记"));
                }
                let task = Task::new(self.title.read(cx).value().to_string(), None, None, refs)?;
                self.selected = Some(self.host.create_task(task)?.id());
                self.title.update(cx, |v, cx| v.set_value("", window, cx));
                self.comment.update(cx, |v, cx| v.set_value("", window, cx));
                return Ok("已创建任务");
            }
            Operation::Export(reference) => {
                let markdown = self.host.export_document_markdown(reference)?;
                cx.write_to_clipboard(ClipboardItem::new_string(markdown));
                return Ok("已导出当前画布中的 Markdown 到剪贴板");
            }
            Operation::Load(reference) => {
                let version = self.host.pin_document(reference)?.version;
                let original = self.host.export_document_markdown(reference)?;
                self.body
                    .update(cx, |v, cx| v.set_value(original.clone(), window, cx));
                self.draft = Some(Draft {
                    reference,
                    version,
                    original,
                });
                return Ok("编辑的是画布文档，保存后请保存画布");
            }
            _ => {}
        }
        let shown = self.selected_task()?;
        let id = shown.id();
        let current = self.host.get_task(id)?;
        if current.revision() != shown.revision() {
            return Err(invalid("任务已更新，请重新核对后操作"));
        }
        match op {
            Operation::Ready => self.host.mark_ready(id)?,
            Operation::Start => self.host.start_task(id)?,
            Operation::Propose => self.host.propose_completion(id)?,
            Operation::Review(outcome) => {
                let reviewer = self.reviewer.as_ref().ok_or_else(|| {
                    AppError::new(
                        ErrorCode::PermissionDenied,
                        "宿主未提供可信审阅身份，无法提交决定",
                    )
                })?;
                let comment = self.comment.read(cx).value().trim().to_owned();
                let reviewed = self.host.apply_review(
                    id,
                    reviewer,
                    outcome,
                    (!comment.is_empty()).then_some(comment),
                )?;
                self.comment.update(cx, |v, cx| v.set_value("", window, cx));
                reviewed
            }
            Operation::Save => {
                let draft = self.draft.as_ref().ok_or_else(|| invalid("未加载文档"))?;
                if current.status() != TaskStatus::InProgress
                    || !current.document_references().contains(&draft.reference)
                {
                    return Err(invalid("任务不允许编辑该文档"));
                }
                let text = self.body.read(cx).value();
                if text.as_str() == draft.original {
                    return Err(invalid("正文没有变化"));
                }
                // Snapshots are for inspection only. Submit to the live pane,
                // preserving its plugins, actor and optimistic read-set check.
                let pane = workspace
                    .panes
                    .iter()
                    .find(|p| p.state.read(cx).engine.document().id == draft.reference.canvas_id)
                    .ok_or_else(|| invalid("请重新打开关联画布"))?;
                self.host.pin_document(draft.reference)?;
                pane.state.update(cx, |state, cx| {
                    DocumentWorkbenchService::import_markdown(
                        &mut state.engine,
                        draft.reference,
                        text.as_str(),
                        state.actor,
                        Some(draft.version),
                        default_document_transform(),
                    )?;
                    state.dirty = true;
                    cx.notify();
                    Ok::<_, AppError>(())
                })?;
                self.draft = None;
                self.refresh_canvases(workspace, cx);
                return Ok("已写入画布，请保存画布");
            }
            _ => return Err(invalid("操作不可用")),
        };
        Ok("任务状态已更新")
    }
}

impl Workspace {
    pub(crate) fn toggle_company(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.company {
            if panel.draft.is_some() {
                panel.notice = "请先保存或放弃当前编辑".into();
            } else {
                self.company = None;
                self.canvas_focus_handle(cx).focus(window, cx);
            }
        } else {
            // No authenticated company session in the canvas shell yet.
            match Panel::new(TomlRoster::default(), None, window, cx) {
                Ok(mut panel) => {
                    panel.refresh_canvases(self, cx);
                    panel.title.focus_handle(cx).focus(window, cx);
                    self.company = Some(panel);
                }
                Err(e) => self.error = Some(crate::ui_error::UiError::from(e)),
            }
        }
        cx.notify();
    }

    fn company_action(&mut self, op: Operation, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut panel) = self.company.take() else {
            return;
        };
        let result = panel.run(op, self, window, cx);
        panel.notice = result.map(str::to_owned).unwrap_or_else(|e| e.to_string());
        // Even an error may have persisted a blocked or invalidated review.
        match panel.host.list_tasks() {
            Ok(tasks) => panel.tasks = tasks,
            Err(e) => {
                panel.tasks.clear();
                panel.notice = e.to_string();
            }
        }
        self.company = Some(panel);
        cx.notify();
    }

    pub(super) fn company_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.company.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let button = |key: &'static str, label: &'static str, op: Operation| {
            Button::new(key)
                .label(label)
                .on_click(cx.listener(move |w, _, window, cx| w.company_action(op, window, cx)))
        };
        let mut view =
            v_flex()
                .absolute()
                .top(px(46.))
                .right_2()
                .bottom(px(34.))
                .w(px(540.))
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
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(format!("公司工作台 · {} 项任务", panel.tasks.len())),
                        )
                        .child(button("company-refresh", "刷新", Operation::Refresh))
                        .child(Button::new("company-close").ghost().label("关闭").on_click(
                            cx.listener(|w, _, window, cx| w.toggle_company(window, cx)),
                        )),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&panel.title)))
                        .child(button(
                            "company-create",
                            "关联选中复合文档并新建",
                            Operation::Create,
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(panel.notice.clone()),
                );
        let mut list = div().id("company-list").max_h(px(135.)).overflow_y_scroll();
        for (i, task) in panel.tasks.iter().enumerate() {
            let id = task.id();
            list = list.child(
                div()
                    .id(("company-task", i))
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(panel.selected == Some(id), |d| {
                        d.bg(cx.theme().accent.alpha(0.2))
                    })
                    .child(format!("{} · {}", status(task.status()), task.title()))
                    .on_click(cx.listener(move |w, _, window, cx| {
                        w.company_action(Operation::Select(id), window, cx)
                    })),
            );
        }
        view = view.child(list);
        let Ok(task) = panel.selected_task() else {
            return Some(
                view.child("选择任务，或打开画布后新建任务")
                    .into_any_element(),
            );
        };
        let mut detail = div()
            .id("company-detail")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(format!("{} · {}", task.title(), status(task.status())))
            .child(div().text_xs().text_color(muted).child(format!(
                "{} · r{}",
                task.id(),
                task.revision()
            )))
            .child(format!(
                "部门：{} · 执行人：{}",
                task.department_id().map_or("未指定", |d| d.as_str()),
                task.assignee_id().map_or("未指派", EmployeeId::as_str)
            ))
            .children(task.blocked_reason().map(str::to_owned));
        for (i, reference) in task.document_references().iter().copied().enumerate() {
            let baseline = task
                .baseline_pins()
                .iter()
                .find(|p| p.reference == reference);
            let candidate = task
                .candidate_pins()
                .iter()
                .find(|p| p.reference == reference);
            let live = match panel.host.pin_document(reference) {
                Ok(pin) => {
                    let state = match baseline {
                        None => "未固定",
                        Some(b) if b.content_hash == pin.content_hash => "未变更",
                        Some(_) => "已变更",
                    };
                    let review = match candidate {
                        Some(p) if p.content_hash != pin.content_hash => " · 候选已过期",
                        _ => "",
                    };
                    format!("当前 v{} · {state}{review}", pin.version)
                }
                Err(e) => e.to_string(),
            };
            let mut row = div()
                .mt_2()
                .p_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .text_xs()
                .child(format!("画布 {}", reference.canvas_id))
                .child(format!("文档 {}", reference.node_id))
                .child(live);
            for (label, pin) in [("基线", baseline), ("候选", candidate)] {
                if let Some(pin) = pin {
                    row = row.child(format!(
                        "{label} v{} · {}",
                        pin.version,
                        pin.content_hash.chars().take(16).collect::<String>()
                    ));
                }
            }
            let controls = h_flex()
                .gap_2()
                .child(
                    Button::new(("company-export", i))
                        .ghost()
                        .label("导出 Markdown 到剪贴板")
                        .on_click(cx.listener(move |w, _, window, cx| {
                            w.company_action(Operation::Export(reference), window, cx)
                        })),
                )
                .child(
                    Button::new(("company-load", i))
                        .label(if task.status() == TaskStatus::InProgress {
                            "编辑 Markdown"
                        } else {
                            "查看正文"
                        })
                        .on_click(cx.listener(move |w, _, window, cx| {
                            w.company_action(Operation::Load(reference), window, cx)
                        })),
                );
            detail = detail.child(row.child(controls));
        }
        if let Some(draft) = &panel.draft {
            let editable = task.status() == TaskStatus::InProgress;
            detail = detail
                .child(format!(
                    "文档 {} · v{}",
                    draft.reference.node_id, draft.version
                ))
                .child(Textarea::new(&panel.body).h(px(200.)).readonly(!editable))
                .child(
                    h_flex()
                        .gap_2()
                        .when(editable, |d| {
                            d.child(button("company-save", "保存到画布", Operation::Save).primary())
                        })
                        .child(button(
                            "company-discard",
                            if editable {
                                "放弃编辑"
                            } else {
                                "关闭正文"
                            },
                            Operation::Discard,
                        )),
                );
        }
        for diff in task.diffs().iter().chain(task.partial_diffs()) {
            detail = detail.child(format!(
                "变更 {} · v{} → v{}",
                diff.reference.node_id, diff.before_version, diff.after_version
            ));
        }
        for advice in task.ai_suggestions() {
            detail = detail.child(div().text_color(muted).child(format!(
                "AI 建议（非审核）· {}：{}",
                advice.advisor_id, advice.rationale
            )));
        }
        for review in task.review_history() {
            detail = detail.child(format!(
                "审阅记录 · {} · {:?} · {}",
                review.reviewer_id(),
                review.outcome(),
                review.comment().unwrap_or_default()
            ));
        }
        if panel.draft.is_none() {
            detail = match task.status() {
                TaskStatus::Proposed => {
                    detail.child(button("company-ready", "标记就绪", Operation::Ready))
                }
                TaskStatus::Ready => {
                    detail.child(button("company-start", "开始并固定版本", Operation::Start))
                }
                TaskStatus::InProgress => detail
                    .child(button("company-propose", "提交完成提案", Operation::Propose).primary()),
                TaskStatus::AwaitingDocumentReview => detail
                    .child(panel.reviewer.as_ref().map_or_else(
                        || "缺少可信审阅身份，无法提交决定".to_owned(),
                        |r| format!("审阅人：{r}"),
                    ))
                    .child(Input::new(&panel.comment))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(button(
                                "company-changes",
                                "要求修改",
                                Operation::Review(ReviewOutcome::ChangesRequested),
                            ))
                            .child(button(
                                "company-reject",
                                "拒绝",
                                Operation::Review(ReviewOutcome::Rejected),
                            ))
                            .child(
                                button(
                                    "company-accept",
                                    "通过审阅",
                                    Operation::Review(ReviewOutcome::Accepted),
                                )
                                .primary(),
                            ),
                    ),
                _ => detail,
            };
        }
        Some(view.child(detail).into_any_element())
    }
}
