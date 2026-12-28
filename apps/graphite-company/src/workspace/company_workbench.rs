//! Workspace overlay. Keep the task aggregate and all decisions behind the host.
use super::Workspace;
use crate::company_workbench::{
    assignment_ui::Desk,
    canvas_task_repository::CanvasTaskRepository,
    document_adapter::{DocumentWorkbenchService, default_document_transform},
    model::{EmployeeId, ReviewOutcome, TaskId, TaskStatus},
    task::Task,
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

struct Draft {
    reference: CanvasRef,
    version: u64,
    original: String,
}

pub(super) struct Panel {
    assignee: Entity<InputState>,
    reviewer: Option<EmployeeId>,
    selected: Option<TaskId>,
    title: Entity<InputState>,
    comment: Entity<InputState>,
    body: Entity<TextareaState>,
    draft: Option<Draft>,
}

#[derive(Clone, Copy)]
enum Operation {
    Refresh,
    Create,
    Select(TaskId),
    Assign(TaskId, u64),
    Unassign(TaskId, u64),
    Undo,
    Redo,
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
    fn open() -> AppResult<Desk> {
        let store = pg_config::FileConfigStore::with_default_directory();
        let dir = store
            .path()
            .parent()
            .ok_or_else(|| invalid("无法定位应用数据目录"))?
            .join("agent-company");
        std::fs::create_dir_all(&dir).map_err(|e| {
            AppError::new(ErrorCode::StorageIoError, "无法创建工作台目录").with_source(e)
        })?;
        Desk::new(CanvasTaskRepository::open(
            dir.join("company_tasks.graphite"),
        )?)
    }

    fn new(
        desk: &Desk,
        reviewer: Option<EmployeeId>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        Self {
            selected: desk.tasks.first().map(Task::id),
            assignee: cx.new(|cx| InputState::new(window, cx).placeholder("新负责人工号")),
            reviewer,
            title: cx.new(|cx| InputState::new(window, cx).placeholder("任务标题")),
            comment: cx.new(|cx| InputState::new(window, cx).placeholder("审阅意见（可选）")),
            body: cx.new(|cx| TextareaState::new(window, cx).placeholder("Markdown 正文")),
            draft: None,
        }
    }

    fn refresh_canvases(desk: &mut Desk, workspace: &Workspace, cx: &Context<Workspace>) {
        desk.host.engines_mut().refresh(|| {
            workspace
                .panes
                .iter()
                .filter_map(|pane| {
                    let state = pane.state.read(cx);
                    Desk::preview(state)
                })
                .collect()
        });
    }

    fn selected_task<'a>(&self, desk: &'a Desk) -> AppResult<&'a Task> {
        desk.tasks
            .iter()
            .find(|task| Some(task.id()) == self.selected)
            .ok_or_else(|| invalid("请先选择任务"))
    }

    fn run(
        &mut self,
        desk: &mut Desk,
        op: Operation,
        workspace: &Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> AppResult<&'static str> {
        if !matches!(op, Operation::Assign(..) | Operation::Unassign(..)) {
            Self::refresh_canvases(desk, workspace, cx);
        }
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
                self.assignee
                    .update(cx, |v, cx| v.set_value("", window, cx));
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
                self.selected = Some(desk.host.create_task(task)?.id());
                self.assignee
                    .update(cx, |v, cx| v.set_value("", window, cx));
                self.title.update(cx, |v, cx| v.set_value("", window, cx));
                self.comment.update(cx, |v, cx| v.set_value("", window, cx));
                return Ok("已创建任务");
            }
            Operation::Export(reference) => {
                let markdown = desk.host.export_document_markdown(reference)?;
                cx.write_to_clipboard(ClipboardItem::new_string(markdown));
                return Ok("已导出当前画布中的 Markdown 到剪贴板");
            }
            Operation::Load(reference) => {
                let version = desk.host.pin_document(reference)?.version;
                let original = desk.host.export_document_markdown(reference)?;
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
        let shown = self.selected_task(desk)?;
        if let Operation::Assign(id, revision) | Operation::Unassign(id, revision) = op {
            if id != shown.id() || revision != shown.revision() {
                return Err(invalid("任务选择已变，请重新确认"));
            }
            let next = if matches!(op, Operation::Assign(..)) {
                Some(
                    EmployeeId::new(self.assignee.read(cx).value().to_string())
                        .map_err(|_| invalid("请输入新负责人工号"))?,
                )
            } else {
                None
            };
            if next.as_ref() == shown.assignee_id() {
                return Err(invalid("负责人没有变化"));
            }
            let notice = workspace.state.update(cx, |state, cx| {
                let result = desk.assign(state, id, revision, next.as_ref());
                cx.notify();
                result
            })?;
            self.assignee
                .update(cx, |v, cx| v.set_value("", window, cx));
            return Ok(notice);
        }
        let id = shown.id();
        let current = desk.host.get_task(id)?;
        if current.revision() != shown.revision() {
            return Err(invalid("任务已更新，请重新核对后操作"));
        }
        match op {
            Operation::Ready => desk.host.mark_ready(id)?,
            Operation::Start => desk.host.start_task(id)?,
            Operation::Propose => desk.host.propose_completion(id)?,
            Operation::Review(outcome) => {
                let reviewer = self.reviewer.as_ref().ok_or_else(|| {
                    AppError::new(
                        ErrorCode::PermissionDenied,
                        "宿主未提供可信审阅身份，无法提交决定",
                    )
                })?;
                let comment = self.comment.read(cx).value().trim().to_owned();
                let reviewed = desk.host.apply_review(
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
                desk.host.pin_document(draft.reference)?;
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
                Self::refresh_canvases(desk, workspace, cx);
                return Ok("已写入画布，请保存画布");
            }
            _ => return Err(invalid("操作不可用")),
        };
        Ok("任务状态已更新")
    }
}

impl Workspace {
    pub(crate) fn toggle_company(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let access = self.state.read(cx).company.clone();
        let mut slot = access.desk.borrow_mut();
        if let Some(panel) = &mut self.company {
            if panel.draft.is_some() {
                if let Some(desk) = slot.as_mut() {
                    desk.notice = "请先保存或放弃当前编辑".into();
                }
            } else {
                if let Some(desk) = slot.as_mut() {
                    desk.host.engines_mut().refresh(Vec::new);
                }
                self.company = None;
                self.canvas_focus_handle(cx).focus(window, cx);
            }
        } else {
            let desk = match slot.as_mut() {
                Some(desk) => {
                    desk.notice.clear();
                    desk.refresh();
                    desk
                }
                None => match Panel::open() {
                    Ok(desk) => slot.insert(desk),
                    Err(e) => {
                        self.error = Some(crate::ui_error::UiError::from(e));
                        cx.notify();
                        return;
                    }
                },
            };
            Panel::refresh_canvases(desk, self, cx);
            let panel = Panel::new(desk, None, window, cx);
            panel.title.focus_handle(cx).focus(window, cx);
            self.company = Some(panel);
        }
        cx.notify();
    }

    fn company_action(&mut self, op: Operation, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut panel) = self.company.take() else {
            return;
        };
        let access = self.state.read(cx).company.clone();
        if matches!(op, Operation::Undo | Operation::Redo) && panel.draft.is_none() {
            let redo = matches!(op, Operation::Redo);
            let result = self.state.update(cx, |state, cx| {
                if state.show_welcome || state.tabs.is_empty() {
                    return Err(invalid("请先打开画布"));
                }
                let replay = state.replay_ui(redo);
                cx.notify();
                replay
            });
            if let Some(desk) = access.desk.borrow_mut().as_mut() {
                if !desk.tasks.is_empty() {
                    desk.notice = match result {
                        Ok(true) if redo => "已重做当前画布的操作".into(),
                        Ok(true) => "已撤销当前画布的操作".into(),
                        Ok(false) => "没有可回放的操作".into(),
                        Err(error) => error.message,
                    };
                }
                Panel::refresh_canvases(desk, self, cx);
            }
        } else if let Some(desk) = access.desk.borrow_mut().as_mut() {
            desk.notice = panel
                .run(desk, op, self, window, cx)
                .map(str::to_owned)
                .unwrap_or_else(|e| e.to_string());
            desk.refresh();
        }
        self.company = Some(panel);
        cx.notify();
    }

    pub(super) fn company_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.company.as_ref()?;
        let access = &self.state.read(cx).company;
        let slot = access.desk.borrow();
        let desk = slot.as_ref()?;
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
                                .child(format!("公司工作台 · {} 项任务", desk.tasks.len())),
                        )
                        .child(button("company-refresh", "刷新", Operation::Refresh))
                        .child(
                            Button::new("company-documents")
                                .ghost()
                                .label("公司文档")
                                .on_click(cx.listener(|w, _, window, cx| {
                                    w.open_company_documents(window, cx)
                                })),
                        )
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
                .child(div().text_xs().text_color(muted).child(desk.notice.clone()));
        let mut list = div().id("company-list").max_h(px(135.)).overflow_y_scroll();
        for (i, task) in desk.tasks.iter().enumerate() {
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
        let Ok(task) = panel.selected_task(desk) else {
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
        if panel.draft.is_none() {
            detail = detail.child(
                h_flex()
                    .gap_2()
                    .child(button("company-undo", "撤销当前画布", Operation::Undo))
                    .child(button("company-redo", "重做当前画布", Operation::Redo)),
            );
            if task.status().is_terminal() {
                detail = detail.child("任务已关闭，无法变更负责人");
            } else if access.session.borrow().is_none() {
                detail = detail.child("宿主未提供可信分配授权，无法变更负责人");
            } else {
                detail = detail.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&panel.assignee)))
                        .child(button(
                            "company-assign",
                            "变更负责人",
                            Operation::Assign(task.id(), task.revision()),
                        ))
                        .when(task.assignee_id().is_some(), |d| {
                            d.child(button(
                                "company-unassign",
                                "解除分配",
                                Operation::Unassign(task.id(), task.revision()),
                            ))
                        }),
                );
            }
        }
        for (i, reference) in task.document_references().iter().copied().enumerate() {
            let baseline = task
                .baseline_pins()
                .iter()
                .find(|p| p.reference == reference);
            let candidate = task
                .candidate_pins()
                .iter()
                .find(|p| p.reference == reference);
            let live = match desk.host.pin_document(reference) {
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
