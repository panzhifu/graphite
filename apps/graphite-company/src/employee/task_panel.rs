//! Task interface: standalone board/list page and embedded per-agent task panel.

mod actions;
mod board;
mod create;
mod create_dialog;
mod detail;
mod dialogs;
mod drop;
mod focus;
mod format;
mod list;
mod page;
mod pr;
mod prefs;
mod relation;
mod render;

use std::collections::HashMap;

use self::actions::{
    AssigneeFilter, DepartmentFilter, PriorityFilter, ProjectFilter, TaskAction, TaskFilter,
    TaskSnapshot, execute, load_snapshot, sort_tasks, task_matches_query,
};
use self::create_dialog::CreateTaskDialog;
use self::drop::{ConfirmPrompt, ReasonPrompt};
use crate::company_workbench::model::{Priority, TaskId, TaskStatus};
use crate::company_workbench::task::Task;
use crate::company_workbench::task_activity::{TaskActivity, latest_snapshot};
use gpui_kit::{
    App, Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render,
    ScrollHandle, SharedString, TestSupportExt, Window,
    component::{
        ActiveTheme,
        input::{InputEvent, InputState},
    },
    div,
    prelude::*,
    px,
};

pub(super) enum TaskPanelEvent {
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskSurface {
    Page,
    Embedded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskView {
    Board,
    List,
}

pub(super) struct TaskPanel {
    surface: TaskSurface,
    view: TaskView,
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
    filters_open: bool,
    selected: Option<TaskId>,
    search: gpui_kit::Entity<InputState>,
    query: String,
    comment: gpui_kit::Entity<InputState>,
    focus: FocusHandle,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    board_scroll: ScrollHandle,
    lane_scrolls: Vec<ScrollHandle>,
    lane_order: Vec<TaskFilter>,
    hidden_lanes: Vec<TaskFilter>,
    lanes_open: bool,
    create_dialog: Option<CreateTaskDialog>,
    confirm_prompt: Option<ConfirmPrompt>,
    reason_prompt: Option<ReasonPrompt>,
    activities: HashMap<String, TaskActivity>,
    drag_over: Option<TaskFilter>,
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
        Self::with_surface(TaskSurface::Page, window, cx)
    }

    fn with_surface(surface: TaskSurface, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let comment =
            cx.new(|cx| InputState::new(window, cx).placeholder("评论 / 审阅意见 / 原因"));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索任务标题 / 编号 / 负责人"));
        cx.subscribe_in(
            &search,
            window,
            |panel, _input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    panel.query = panel.search.read(cx).value().trim().to_lowercase();
                    panel.list_scroll.set_offset(Default::default());
                    panel.board_scroll.set_offset(Default::default());
                    cx.notify();
                }
            },
        )
        .detach();
        let (view, lane_order, hidden_lanes) = match surface {
            TaskSurface::Page => prefs::load_board_preferences(),
            TaskSurface::Embedded => (
                prefs::load_embedded_view(),
                TaskFilter::LANES.to_vec(),
                Vec::new(),
            ),
        };
        let mut panel = Self {
            surface,
            view,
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
            filters_open: false,
            selected: None,
            search,
            query: String::new(),
            comment,
            focus,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            board_scroll: ScrollHandle::new(),
            lane_scrolls: TaskFilter::LANES
                .iter()
                .map(|_| ScrollHandle::new())
                .collect(),
            lane_order,
            hidden_lanes,
            lanes_open: false,
            create_dialog: None,
            confirm_prompt: None,
            reason_prompt: None,
            activities: HashMap::new(),
            drag_over: None,
        };
        panel.reload(cx);
        panel.start_activity_watch(cx);
        panel
    }

    fn start_activity_watch(&mut self, cx: &mut Context<Self>) {
        self.activities = latest_snapshot();
        let receiver = crate::company_workbench::task_activity_notify::subscribe();
        cx.spawn(async move |this, cx| {
            while receiver.recv().await.is_ok() {
                let snapshot = latest_snapshot();
                let Ok(()) = this.update(cx, |panel, cx| {
                    let unknown = panel.has_unknown_activity_task(&snapshot);
                    if panel.activities != snapshot {
                        panel.activities = snapshot;
                        cx.notify();
                    }
                    if unknown {
                        panel.reload(cx);
                    }
                }) else {
                    break;
                };
            }
        })
        .detach();
    }

    fn activity_for(&self, task: &Task) -> Option<&TaskActivity> {
        self.activities.get(&task.id().to_string())
    }

    fn has_unknown_activity_task(&self, snapshot: &HashMap<String, TaskActivity>) -> bool {
        let Some(Ok(data)) = &self.snapshot else {
            return false;
        };
        snapshot.keys().any(|task_id| {
            !data
                .tasks
                .iter()
                .any(|task| &task.id().to_string() == task_id)
        })
    }

    fn set_drag_over(&mut self, lane: Option<TaskFilter>, cx: &mut Context<Self>) {
        if self.drag_over != lane {
            self.drag_over = lane;
            cx.notify();
        }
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
        let created = matches!(&action, TaskAction::Create(_));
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
                        let updated_status = updated.status();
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
                        if created {
                            panel.create_dialog = None;
                        }
                        let prefix = if created {
                            "任务已创建"
                        } else {
                            "任务已更新"
                        };
                        panel.set_notice(
                            Ok(format!("{prefix} · {}", status_label(updated_status))),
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

    /// Visible tasks after relation filters, search query and status grouping.
    fn visible_tasks<'a>(&self, snapshot: &'a TaskSnapshot, filter: TaskFilter) -> Vec<&'a Task> {
        let mut tasks: Vec<&Task> = snapshot
            .tasks
            .iter()
            .filter(|task| {
                filter.matches(task.status())
                    && self.assignee_filter.matches(task)
                    && self.project_filter.matches(task)
                    && self.priority_filter.matches(task)
                    && self.department_filter.matches(task)
                    && task_matches_query(task, snapshot, &self.query)
            })
            .collect();
        sort_tasks(&mut tasks);
        tasks
    }

    fn ordered_lanes(&self) -> Vec<TaskFilter> {
        self.lane_order
            .iter()
            .copied()
            .filter(|lane| !self.hidden_lanes.contains(lane))
            .collect()
    }

    fn has_active_filters(&self) -> bool {
        self.filter != TaskFilter::All
            || self.assignee_filter != AssigneeFilter::All
            || self.project_filter != ProjectFilter::All
            || self.priority_filter != PriorityFilter::All
            || self.department_filter != DepartmentFilter::All
            || !self.query.trim().is_empty()
    }

    pub(super) fn button(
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

    pub(super) fn option_chip(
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
}

impl Render for TaskPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.surface {
            TaskSurface::Page => self.page_root(cx).into_any_element(),
            TaskSurface::Embedded => self.embedded_root(cx).into_any_element(),
        }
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
