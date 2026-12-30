//! PR-style task panel: filtered list view and change-request detail view.

mod actions;
mod detail;
mod focus;
mod pr;
mod relation;

use self::actions::{
    AssigneeFilter, DepartmentFilter, PriorityFilter, ProjectFilter, TaskAction, TaskFilter,
    TaskSnapshot, execute, load_snapshot, sort_tasks,
};
use crate::company_workbench::model::{Priority, TaskId, TaskStatus};
use crate::company_workbench::task::Task;
use gpui_kit::{
    App, Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render,
    ScrollHandle, SharedString, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable as _, button::Button, h_flex, input::InputState, v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

pub(super) enum TaskPanelEvent {
    Close,
}

pub(super) struct TaskPanel {
    snapshot: Option<Result<TaskSnapshot, String>>,
    loading: bool,
    action_busy: bool,
    notice: Option<Result<String, String>>,
    project_check: Option<Result<String, String>>,
    filter: TaskFilter,
    assignee_filter: AssigneeFilter,
    project_filter: ProjectFilter,
    priority_filter: PriorityFilter,
    department_filter: DepartmentFilter,
    show_rendered: bool,
    selected: Option<TaskId>,
    comment: gpui_kit::Entity<InputState>,
    focus: FocusHandle,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

impl EventEmitter<TaskPanelEvent> for TaskPanel {}

pub(super) fn priority_color(
    priority: Priority,
    theme: &gpui_kit::component::Theme,
) -> gpui_kit::Hsla {
    match priority {
        Priority::Urgent => theme.danger,
        Priority::High => theme.warning,
        Priority::Normal => theme.primary,
        Priority::Low => theme.muted_foreground,
    }
}

pub(super) fn status_label(status: TaskStatus) -> &'static str {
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

impl TaskPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let comment =
            cx.new(|cx| InputState::new(window, cx).placeholder("评论 / 审阅意见 / 原因"));
        let mut panel = Self {
            snapshot: None,
            loading: false,
            action_busy: false,
            notice: None,
            project_check: None,
            filter: TaskFilter::All,
            assignee_filter: AssigneeFilter::All,
            project_filter: ProjectFilter::All,
            priority_filter: PriorityFilter::All,
            department_filter: DepartmentFilter::All,
            show_rendered: false,
            selected: None,
            comment,
            focus,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_snapshot() })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                if let Ok(snapshot) = &result
                    && let Some(selected) = panel.selected
                    && !snapshot.tasks.iter().any(|task| task.id() == selected)
                {
                    panel.selected = None;
                }
                panel.snapshot = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn run_action(&mut self, action: TaskAction, cx: &mut Context<Self>) {
        if self.action_busy {
            return;
        }
        self.action_busy = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { execute(action) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.action_busy = false;
                match result {
                    Ok(updated) => {
                        if let Some(Ok(snapshot)) = &mut panel.snapshot {
                            if let Some(existing) = snapshot
                                .tasks
                                .iter_mut()
                                .find(|task| task.id() == updated.id())
                            {
                                *existing = updated;
                            } else {
                                snapshot.tasks.push(updated);
                            }
                        }
                        panel.set_notice(
                            Ok(format!(
                                "任务已更新 · {}",
                                status_label(
                                    panel
                                        .selected
                                        .and_then(|id| panel.task(id).map(Task::status))
                                        .unwrap_or(TaskStatus::Proposed)
                                )
                            )),
                            cx,
                        );
                    }
                    Err(error) => panel.set_notice(Err(error), cx),
                }
            });
        })
        .detach();
    }

    fn run_project_check(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if self.action_busy {
            return;
        }
        self.action_busy = true;
        self.project_check = Some(Err("正在检查项目 worktree…".into()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { actions::check_project(id) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.action_busy = false;
                panel.project_check = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_notice(&mut self, notice: Result<String, String>, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        cx.notify();
    }

    fn comment_text(&self, cx: &App) -> String {
        self.comment.read(cx).value().trim().to_owned()
    }

    fn task(&self, id: TaskId) -> Option<&Task> {
        let Some(Ok(snapshot)) = &self.snapshot else {
            return None;
        };
        snapshot.tasks.iter().find(|task| task.id() == id)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(TaskPanelEvent::Close);
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        self.action_button(id, label, false, cx, click)
    }

    pub(super) fn action_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .when(primary, |button| {
                button
                    .bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .hover(move |style| style.bg(theme.primary.alpha(0.85)))
            })
            .when(!primary, |button| {
                button
                    .bg(theme.muted.alpha(0.5))
                    .text_color(theme.foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .when(self.action_busy, |button| button.opacity(0.5))
            .child(label.into())
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.action_busy {
                    this.focus.focus(window, cx);
                    click(this, cx);
                }
            }))
            .test_support()
    }

    fn filter_chip(&self, filter: TaskFilter, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.filter == filter;
        div()
            .id(ElementId::Name(
                format!("task-filter-{}", filter.label()).into(),
            ))
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.))
            .px(px(9.))
            .rounded(px(7.))
            .text_size(px(11.))
            .whitespace_nowrap()
            .flex_shrink_0()
            .cursor_pointer()
            .when(active, |chip| {
                chip.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
            })
            .when(!active, |chip| {
                chip.text_color(theme.muted_foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .child(filter.label())
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.filter = filter;
                panel.list_scroll.set_offset(Default::default());
                cx.notify();
            }))
            .test_support()
    }

    fn option_chip(
        &self,
        id: String,
        label: String,
        active: bool,
        cx: &Context<Self>,
        select: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id(ElementId::Name(id.into()))
            .flex()
            .items_center()
            .justify_center()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(7.))
            .text_size(px(11.))
            .whitespace_nowrap()
            .flex_shrink_0()
            .cursor_pointer()
            .when(active, |chip| {
                chip.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
            })
            .when(!active, |chip| {
                chip.text_color(theme.muted_foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .child(label)
            .on_click(cx.listener(move |panel, _, _, cx| select(panel, cx)))
            .test_support()
    }

    fn list_view(&self, snapshot: &TaskSnapshot, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let mut tasks: Vec<&Task> = snapshot
            .tasks
            .iter()
            .filter(|task| {
                self.filter.matches(task.status())
                    && self.assignee_filter.matches(task)
                    && self.project_filter.matches(task)
                    && self.priority_filter.matches(task)
                    && self.department_filter.matches(task)
            })
            .collect();
        sort_tasks(&mut tasks);
        let mut list = v_flex().w_full().gap_2().p_3();
        if tasks.is_empty() {
            list = list.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(if snapshot.tasks.is_empty() {
                        "暂无任务。可以在总智能体对话中通过 company.task 工具创建和分派任务，然后点击刷新。"
                    } else {
                        "当前筛选条件下没有任务。"
                    }),
            );
        }
        for task in tasks {
            let id = task.id();
            let status = task.status();
            let priority = task.priority();
            let priority_tone = priority_color(priority, theme);
            let color = match status {
                TaskStatus::Completed => theme.success,
                TaskStatus::Blocked | TaskStatus::Cancelled => theme.danger,
                TaskStatus::InProgress | TaskStatus::AwaitingDocumentReview => theme.primary,
                _ => theme.muted_foreground,
            };
            let assignee = task.assignee_id().map_or_else(
                || "未分派".to_owned(),
                |id| snapshot.employee_label(id.as_str()),
            );
            let project = task
                .project_id()
                .map(|id| format!(" · 项目 {id}"))
                .unwrap_or_default();
            let pr = task
                .pull_request()
                .map(|link| {
                    format!(
                        " · PR #{} {}",
                        link.number,
                        self::pr::pr_state_label(link.state)
                    )
                })
                .unwrap_or_default();
            list = list.child(
                v_flex()
                    .id(ElementId::Name(format!("task-card-{}", task.id()).into()))
                    .w_full()
                    .gap_1()
                    .p_2()
                    .rounded(px(9.))
                    .bg(theme.muted.alpha(0.3))
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.muted.alpha(0.55)))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(task.title().to_owned()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .rounded(px(6.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(priority_tone)
                                    .bg(priority_tone.alpha(0.12))
                                    .child(priority.label()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .rounded(px(6.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .text_size(px(11.))
                                    .text_color(color)
                                    .bg(color.alpha(0.12))
                                    .child(status_label(status)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · 负责人 {} · 文档 {} · 变更 {}{project}{pr}",
                                task.id(),
                                assignee,
                                task.document_references().len(),
                                task.diffs().len()
                            )),
                    )
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.selected = Some(id);
                        panel.notice = None;
                        panel.project_check = None;
                        panel.detail_scroll.set_offset(Default::default());
                        cx.notify();
                    })),
            );
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("company-task-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .child(list),
            )
            .child(floating_scrollbar(&self.list_scroll, cx))
            .into_any_element()
    }

    fn detail_root(
        &self,
        task: &Task,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let body = self.detail_view(task, snapshot, cx);
        let mut root = v_flex().size_full().min_h_0();
        if let Some(notice) = &self.notice {
            let (message, is_error) = match notice {
                Ok(message) => (message.clone(), false),
                Err(message) => (message.clone(), true),
            };
            root = root.child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .text_size(px(11.))
                    .text_color(if is_error {
                        cx.theme().danger
                    } else {
                        cx.theme().success
                    })
                    .bg(if is_error {
                        cx.theme().danger.alpha(0.08)
                    } else {
                        cx.theme().success.alpha(0.08)
                    })
                    .child(message),
            );
        }
        root.child(
            h_flex()
                .w_full()
                .px_3()
                .py_2()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    self.button("task-back-list", "← 任务列表", cx, |panel, cx| {
                        panel.selected = None;
                        panel.notice = None;
                        panel.project_check = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("任务详情（PR 式审阅）"),
                ),
        )
        .child(body)
        .into_any_element()
    }
}

impl Render for TaskPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let count = match &self.snapshot {
            Some(Ok(snapshot)) => snapshot.tasks.len(),
            _ => 0,
        };
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::ListTree).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if self.selected.is_some() {
                        "任务详情"
                    } else {
                        "任务"
                    }),
            )
            .when(count > 0, |row| {
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(format!("{count}")),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("task-refresh")
                    .small()
                    .label("刷新")
                    .on_click(cx.listener(|panel, _, _, cx| panel.reload(cx))),
            )
            .child(
                Button::new("task-close")
                    .small()
                    .label("关闭")
                    .on_click(cx.listener(|panel, _, _, cx| panel.close(cx))),
            );

        let body = match &self.snapshot {
            None => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取任务…")
                .into_any_element(),
            Some(Err(error)) => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取任务失败 · {error}"))
                .into_any_element(),
            Some(Ok(snapshot)) => {
                if let Some(selected) = self.selected {
                    if let Some(task) = self.task(selected) {
                        self.detail_root(task, snapshot, cx)
                    } else {
                        div()
                            .p(px(22.))
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("任务不存在或已刷新。")
                            .into_any_element()
                    }
                } else {
                    let mut assignee_options: Vec<(AssigneeFilter, String)> = vec![
                        (AssigneeFilter::All, "全部负责人".into()),
                        (AssigneeFilter::Unassigned, "未分派".into()),
                    ];
                    for profile in &snapshot.employees {
                        assignee_options.push((
                            AssigneeFilter::Employee(profile.employee_id.clone()),
                            format!("{} · {}", profile.employee_id, profile.name),
                        ));
                    }
                    let mut project_options: Vec<(ProjectFilter, String)> = vec![
                        (ProjectFilter::All, "全部项目".into()),
                        (ProjectFilter::Unassigned, "无项目".into()),
                    ];
                    let mut project_ids: Vec<&String> = snapshot.projects.keys().collect();
                    project_ids.sort();
                    for project_id in project_ids {
                        let name = &snapshot.projects[project_id].name;
                        project_options.push((
                            ProjectFilter::Project(project_id.clone()),
                            format!("{project_id} · {name}"),
                        ));
                    }
                    let mut filters = v_flex()
                        .w_full()
                        .gap_1()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex().w_full().flex_wrap().gap_1().children(
                                TaskFilter::ALL
                                    .iter()
                                    .map(|filter| self.filter_chip(*filter, cx)),
                            ),
                        );
                    let mut priority_row = h_flex().w_full().flex_wrap().gap_1();
                    for filter in std::iter::once(PriorityFilter::All)
                        .chain(Priority::ALL.into_iter().rev().map(PriorityFilter::Only))
                    {
                        let active = self.priority_filter == filter;
                        let label = match filter {
                            PriorityFilter::All => "全部优先级".to_owned(),
                            PriorityFilter::Only(priority) => priority.label().to_owned(),
                        };
                        priority_row = priority_row.child(self.option_chip(
                            format!("task-priority-filter-{filter:?}"),
                            label,
                            active,
                            cx,
                            move |panel, cx| {
                                panel.priority_filter = filter;
                                panel.list_scroll.set_offset(Default::default());
                                cx.notify();
                            },
                        ));
                    }
                    filters = filters.child(priority_row);
                    let mut assignee_row = h_flex().w_full().flex_wrap().gap_1();
                    for (filter, label) in assignee_options {
                        let active = self.assignee_filter == filter;
                        let selected = filter.clone();
                        assignee_row = assignee_row.child(self.option_chip(
                            format!("task-assignee-filter-{filter:?}"),
                            label,
                            active,
                            cx,
                            move |panel, cx| {
                                panel.assignee_filter = selected.clone();
                                panel.list_scroll.set_offset(Default::default());
                                cx.notify();
                            },
                        ));
                    }
                    filters = filters.child(assignee_row);
                    let mut project_row = h_flex().w_full().flex_wrap().gap_1();
                    for (filter, label) in project_options {
                        let active = self.project_filter == filter;
                        let selected = filter.clone();
                        project_row = project_row.child(self.option_chip(
                            format!("task-project-filter-{filter:?}"),
                            label,
                            active,
                            cx,
                            move |panel, cx| {
                                panel.project_filter = selected.clone();
                                panel.list_scroll.set_offset(Default::default());
                                cx.notify();
                            },
                        ));
                    }
                    filters = filters.child(project_row);
                    let mut department_options: Vec<(DepartmentFilter, String)> = vec![
                        (DepartmentFilter::All, "全部部门".into()),
                        (DepartmentFilter::Unassigned, "未分配部门".into()),
                    ];
                    let mut departments = snapshot.departments.clone();
                    departments.sort_by_key(|department| department.id);
                    for department in departments {
                        department_options.push((
                            DepartmentFilter::Department(department.id.to_string()),
                            format!("{} · {}", department.id, department.name),
                        ));
                    }
                    let mut department_row = h_flex().w_full().flex_wrap().gap_1();
                    for (filter, label) in department_options {
                        let active = self.department_filter == filter;
                        let selected = filter.clone();
                        department_row = department_row.child(self.option_chip(
                            format!("task-department-filter-{filter:?}"),
                            label,
                            active,
                            cx,
                            move |panel, cx| {
                                panel.department_filter = selected.clone();
                                panel.list_scroll.set_offset(Default::default());
                                cx.notify();
                            },
                        ));
                    }
                    filters = filters.child(department_row);
                    let mut column = v_flex().size_full().min_h_0().gap_0();
                    column = column.child(filters);
                    column
                        .child(self.list_view(snapshot, cx))
                        .into_any_element()
                }
            }
        };

        v_flex()
            .id(ElementId::Name("company-task-panel".into()))
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.selected.is_some() {
                        this.selected = None;
                        this.notice = None;
                        this.project_check = None;
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                }
            }))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(header)
            .child(body)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_status_labels_are_stable() {
        assert_eq!(status_label(TaskStatus::AwaitingDocumentReview), "待审阅");
        assert_eq!(status_label(TaskStatus::Completed), "已完成");
    }
}
