//! Standalone task board page: header, filters and board/list switching.

use super::{
    TaskPanel, TaskView,
    actions::{
        AssigneeFilter, DepartmentFilter, PriorityFilter, ProjectFilter, TaskFilter, TaskSnapshot,
    },
    board::TaskDrag,
};
use crate::company_workbench::model::Priority;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled, TestSupportExt,
    assets::IconName,
    component::{ActiveTheme, Icon, Theme, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};

impl TaskPanel {
    pub(super) fn page_root(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let header = self.page_header(&theme, cx);
        let mut page = v_flex()
            .id("company-task-page")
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
                    } else if this.create_dialog.is_some() {
                        this.create_dialog = None;
                        this.notice = None;
                        cx.notify();
                    } else if this.lanes_open {
                        this.lanes_open = false;
                        cx.notify();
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
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(header);
        if self.selected.is_none() {
            page = page.child(self.page_toolbar(&theme, cx));
            if let Some(notice) = &self.notice {
                page = page.child(notice_banner(&theme, notice));
            }
        }
        if self.filters_open
            && self.selected.is_none()
            && let Some(Ok(snapshot)) = &self.snapshot
        {
            page = page.child(self.page_filters(snapshot, &theme, cx));
        }
        let body = match &self.snapshot {
            None => div()
                .p(px(28.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取任务…")
                .into_any_element(),
            Some(Err(error)) => div()
                .p(px(28.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取任务失败 · {error}"))
                .into_any_element(),
            Some(Ok(snapshot)) => {
                if let Some(selected) = self.selected {
                    if let Some(task) = self.task(selected) {
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .items_center()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(1040.))
                                    .h_full()
                                    .min_h_0()
                                    .child(self.detail_root(task, snapshot, cx)),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .p(px(28.))
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("任务不存在或已刷新。")
                            .into_any_element()
                    }
                } else {
                    match self.view {
                        TaskView::Board => self.board_view(snapshot, cx),
                        TaskView::List => self.page_list_view(snapshot, cx),
                    }
                }
            }
        };
        let mut page = page.child(body);
        if let Some(overlay) = self.page_overlay(&theme, cx) {
            page = page.child(overlay);
        }
        page.into_any_element()
    }

    fn page_stats(&self) -> String {
        match &self.snapshot {
            None => "正在读取任务…".to_owned(),
            Some(Err(error)) => format!("读取任务失败 · {error}"),
            Some(Ok(snapshot)) => {
                let count = |filter: TaskFilter| {
                    snapshot
                        .tasks
                        .iter()
                        .filter(|task| filter.matches(task.status()))
                        .count()
                };
                let mut summary = format!(
                    "{} 个任务 · 待开始 {} · 进行中 {} · 待审阅 {} · 已完成 {} · 已阻塞 {}",
                    snapshot.tasks.len(),
                    count(TaskFilter::Todo),
                    count(TaskFilter::InProgress),
                    count(TaskFilter::Review),
                    count(TaskFilter::Completed),
                    count(TaskFilter::Blocked),
                );
                let cancelled = count(TaskFilter::Cancelled);
                if cancelled > 0 {
                    summary.push_str(&format!(" · 已取消 {cancelled}"));
                }
                summary
            }
        }
    }

    fn page_header(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(24.))
            .py(px(14.))
            .gap(px(12.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .size(px(38.))
                    .rounded(px(11.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.primary.alpha(0.12))
                    .border_1()
                    .border_color(theme.primary.alpha(0.18))
                    .child(
                        Icon::new(IconName::ListTree)
                            .size(px(19.))
                            .text_color(theme.primary),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .min_w_0()
                    .flex_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("任务"),
                            )
                            .when(self.loading || self.action_busy, |row| {
                                row.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.muted_foreground)
                                        .child("同步中…"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(self.page_stats()),
                    ),
            )
            .child(self.view_switch(theme, cx))
            .child(
                div()
                    .w(px(230.))
                    .flex_shrink_0()
                    .child(Input::new(&self.search)),
            )
            .child(self.create_button(theme, cx))
            .child(
                self.action_button("task-page-refresh", "刷新", false, cx, |panel, cx| {
                    panel.reload(cx)
                }),
            )
            .into_any_element()
    }

    fn view_switch(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(99.))
            .bg(theme.muted.alpha(0.6))
            .child(self.view_switch_button(TaskView::Board, IconName::Kanban, "看板", theme, cx))
            .child(self.view_switch_button(TaskView::List, IconName::List, "列表", theme, cx))
            .into_any_element()
    }

    fn view_switch_button(
        &self,
        target: TaskView,
        icon: IconName,
        label: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.view == target;
        div()
            .id(ElementId::Name(format!("task-view-{label}").into()))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(99.))
            .text_size(px(12.))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .cursor_pointer()
            .when(active, |chip| {
                chip.bg(theme.background)
                    .text_color(theme.foreground)
                    .border_1()
                    .border_color(theme.border)
            })
            .when(!active, |chip| {
                chip.text_color(theme.muted_foreground)
                    .hover(move |style| style.text_color(theme.foreground))
            })
            .child(Icon::new(icon).size(px(13.)))
            .child(label)
            .on_click(cx.listener(move |panel, _, _, cx| panel.set_view(target, cx)))
            .test_support()
            .into_any_element()
    }

    fn page_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let summary = match &self.snapshot {
            Some(Ok(snapshot)) => {
                let total = snapshot.tasks.len();
                let visible = self.visible_tasks(snapshot, TaskFilter::All).len();
                if self.has_active_filters() {
                    format!("筛选后 {visible} / {total}")
                } else {
                    format!("共 {total} 个任务")
                }
            }
            _ => String::new(),
        };
        let filters_open = self.filters_open;
        h_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(24.))
            .py(px(8.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("task-page-filters-toggle")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .text_size(px(11.5))
                    .cursor_pointer()
                    .when(filters_open, |chip| {
                        chip.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                    })
                    .when(!filters_open, |chip| {
                        chip.text_color(theme.muted_foreground)
                            .hover(move |style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::SlidersHorizontal).size(px(12.)))
                    .child("筛选")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.filters_open = !panel.filters_open;
                        cx.notify();
                    }))
                    .test_support(),
            )
            .child(
                div()
                    .id("task-page-lanes-toggle")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .text_size(px(11.5))
                    .cursor_pointer()
                    .when(self.lanes_open, |chip| {
                        chip.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                    })
                    .when(!self.lanes_open, |chip| {
                        chip.text_color(theme.muted_foreground)
                            .hover(move |style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::Columns3).size(px(12.)))
                    .child("泳道")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.lanes_open = !panel.lanes_open;
                        panel.notice = None;
                        cx.notify();
                    }))
                    .test_support(),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(summary),
            )
            .into_any_element()
    }

    fn page_filters(
        &self,
        snapshot: &TaskSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut priority_options = Vec::new();
        priority_options.push((PriorityFilter::All, "全部优先级".to_owned()));
        for priority in Priority::ALL.into_iter().rev() {
            priority_options.push((PriorityFilter::Only(priority), priority.label().to_owned()));
        }
        let mut priority_row = filter_row("优先级", theme);
        for (filter, label) in priority_options {
            let active = self.priority_filter == filter;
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
        let mut assignee_row = filter_row("负责人", theme);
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
        let mut project_row = filter_row("项目", theme);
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
        let mut department_row = filter_row("部门", theme);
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

        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(6.))
            .px(px(24.))
            .py(px(10.))
            .border_b_1()
            .border_color(theme.border)
            .child(priority_row)
            .child(assignee_row)
            .child(project_row)
            .child(department_row)
            .into_any_element()
    }
}

impl TaskPanel {
    fn create_button(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = theme.primary.alpha(0.85);
        div()
            .id("task-page-create")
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
            .bg(theme.primary)
            .text_color(theme.primary_foreground)
            .hover(move |style| style.bg(hover_bg))
            .when(self.action_busy, |button| button.opacity(0.5))
            .child("+ 新增任务")
            .on_click(cx.listener(|panel, _, window, cx| {
                if !panel.action_busy {
                    panel.open_create_dialog(window, cx);
                }
            }))
            .test_support()
            .into_any_element()
    }
}

pub(super) fn notice_banner(theme: &Theme, notice: &Result<String, String>) -> AnyElement {
    let (message, is_error) = match notice {
        Ok(message) => (message.clone(), false),
        Err(message) => (message.clone(), true),
    };
    let text_color = if is_error {
        theme.danger
    } else {
        theme.success
    };
    h_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(24.))
        .py(px(7.))
        .gap(px(6.))
        .items_center()
        .border_b_1()
        .border_color(text_color.alpha(0.3))
        .bg(text_color.alpha(0.08))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .text_color(text_color)
                .child(message),
        )
        .into_any_element()
}

fn filter_row(label: &'static str, theme: &Theme) -> gpui_kit::Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(4.))
        .items_center()
        .child(
            div()
                .w(px(44.))
                .flex_shrink_0()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .child(label),
        )
}
