//! Task panel render entry points: embedded panel chrome and shared PR detail root.

use super::{
    TaskPanel, TaskSurface, TaskView,
    actions::{
        AssigneeFilter, DepartmentFilter, PriorityFilter, ProjectFilter, TaskFilter, TaskSnapshot,
    },
    board::TaskDrag,
};
use crate::company_workbench::model::Priority;
use crate::company_workbench::task::Task;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled, TestSupportExt,
    assets::IconName,
    component::{ActiveTheme, Icon, Sizable as _, Theme, button::Button, h_flex, v_flex},
    div,
    prelude::*,
    px,
};

impl TaskPanel {
    pub(super) fn detail_root(
        &self,
        task: &Task,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let back_label = match (self.surface, self.view) {
            (TaskSurface::Page, TaskView::Board) => "← 返回看板",
            _ => "← 任务列表",
        };
        root.child(
            h_flex()
                .w_full()
                .px_3()
                .py_2()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(self.button("task-back-list", back_label, cx, |panel, cx| {
                    panel.selected = None;
                    panel.notice = None;
                    panel.project_check = None;
                    cx.notify();
                }))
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

    pub(super) fn embedded_root(&self, cx: &mut Context<Self>) -> AnyElement {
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
            .when(self.selected.is_none(), |row| {
                row.child(self.embedded_view_button(TaskView::Board, "看板", &theme, cx))
                    .child(self.embedded_view_button(TaskView::List, "列表", &theme, cx))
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
                        .border_color(theme.border);
                    if self.view == TaskView::List {
                        filters = filters.child(
                            h_flex().w_full().flex_wrap().gap_1().children(
                                TaskFilter::ALL
                                    .iter()
                                    .map(|filter| self.filter_chip(*filter, cx)),
                            ),
                        );
                    }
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
                    let content = match self.view {
                        TaskView::Board => self.board_view(snapshot, cx),
                        TaskView::List => self.embedded_list_view(snapshot, cx),
                    };
                    column.child(content).into_any_element()
                }
            }
        };

        let mut root = v_flex()
            .id(ElementId::Name("company-task-panel".into()))
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.reason_prompt.is_some() {
                        this.cancel_reason_prompt(cx);
                    } else if this.confirm_prompt.is_some() {
                        this.cancel_confirm_prompt(cx);
                    } else if this.selected.is_some() {
                        this.selected = None;
                        this.notice = None;
                        this.project_check = None;
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                }
            }))
            .on_mouse_move(cx.listener(|this, _: &gpui_kit::MouseMoveEvent, _, cx| {
                if this.drag_over.is_some() && !cx.has_active_drag() {
                    this.set_drag_over(None, cx);
                }
            }))
            .on_drag_move(
                cx.listener(|this, _: &gpui_kit::DragMoveEvent<TaskDrag>, _, cx| {
                    this.set_drag_over(None, cx);
                }),
            )
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(header);
        if self.selected.is_none()
            && let Some(notice) = &self.notice
        {
            root = root.child(super::page::notice_banner(&theme, notice));
        }
        root = root.child(body);
        if let Some(overlay) = self.page_overlay(&theme, cx) {
            root = root.child(overlay);
        }
        root.test_support().into_any_element()
    }

    fn embedded_view_button(
        &self,
        target: TaskView,
        label: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.view == target;
        div()
            .id(ElementId::Name(
                format!("task-embedded-view-{label}").into(),
            ))
            .flex()
            .items_center()
            .justify_center()
            .h(px(24.))
            .px(px(7.))
            .rounded(px(99.))
            .text_size(px(10.5))
            .cursor_pointer()
            .when(active, |chip| {
                chip.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
            })
            .when(!active, |chip| {
                chip.text_color(theme.muted_foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .child(label)
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.set_embedded_view(target, cx);
            }))
            .test_support()
            .into_any_element()
    }
}
