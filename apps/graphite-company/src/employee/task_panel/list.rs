//! Task list views: embedded compact list and standalone list page.

use super::{
    TaskPanel,
    actions::{TaskFilter, TaskSnapshot, event_summary},
    detail::status_color,
    format::{now_millis, relative_time},
    pr::pr_state_label,
    priority_color, status_label,
};
use crate::company_workbench::model::TaskStatus;
use crate::company_workbench::task::Task;
use crate::company_workbench::task_activity::TaskActivityStatus;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled, TestSupportExt,
    assets::IconName,
    component::{ActiveTheme, Icon, Theme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

impl TaskPanel {
    pub(super) fn embedded_list_view(
        &self,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let tasks = self.visible_tasks(snapshot, self.filter);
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
            let color = status_color(status, theme);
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
                .map(|link| format!(" · PR #{} {}", link.number, pr_state_label(link.state)))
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
                    .when_some(self.activity_for(task).cloned(), |card, activity| {
                        let color = match activity.status {
                            TaskActivityStatus::Running => theme.primary,
                            TaskActivityStatus::Completed => theme.success,
                            TaskActivityStatus::Error => theme.danger,
                        };
                        let elapsed = relative_time(activity.at, now_millis());
                        let preview = if elapsed.is_empty() {
                            activity.preview
                        } else {
                            format!("{} · {elapsed}", activity.preview)
                        };
                        card.child(
                            div()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(color)
                                .child(preview),
                        )
                    })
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

    pub(super) fn page_list_view(
        &self,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let all_tasks = self.visible_tasks(snapshot, TaskFilter::All);
        let mut tabs = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .px(px(20.))
            .pt(px(12.));
        for filter in TaskFilter::ALL {
            let count = all_tasks
                .iter()
                .filter(|task| filter.matches(task.status()))
                .count();
            tabs = tabs.child(self.status_tab_chip(filter, count, cx));
        }
        let tasks = self.visible_tasks(snapshot, self.filter);
        let mut rows = v_flex().w_full().gap(px(6.)).px(px(20.)).pb(px(16.));
        if tasks.is_empty() {
            rows = rows.child(self.list_empty_state(snapshot, &theme));
        }
        for task in tasks {
            rows = rows.child(self.page_list_row(task, snapshot, &theme, cx));
        }
        let header_row = h_flex()
            .w_full()
            .gap(px(8.))
            .px(px(30.))
            .pt(px(12.))
            .pb(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("任务"),
            )
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("状态"),
            )
            .child(
                div()
                    .w(px(110.))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("负责人"),
            )
            .child(
                div()
                    .w(px(86.))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("项目"),
            )
            .child(
                div()
                    .w(px(104.))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("文档 / 变更"),
            )
            .child(
                div()
                    .w(px(76.))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child("更新"),
            );
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(tabs)
            .child(header_row)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("company-task-page-list")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.list_scroll)
                            .child(rows),
                    )
                    .child(floating_scrollbar(&self.list_scroll, cx)),
            )
            .into_any_element()
    }

    fn status_tab_chip(
        &self,
        filter: TaskFilter,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.filter == filter;
        div()
            .id(ElementId::Name(
                format!("task-list-tab-{}", filter.label()).into(),
            ))
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(99.))
            .text_size(px(11.5))
            .cursor_pointer()
            .when(active, |chip| {
                chip.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
            })
            .when(!active, |chip| {
                chip.bg(theme.muted.alpha(0.35))
                    .text_color(theme.muted_foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .child(filter.label())
            .child(
                div()
                    .px(px(5.))
                    .rounded(px(99.))
                    .bg(if active {
                        theme.primary.alpha(0.16)
                    } else {
                        theme.muted.alpha(0.6)
                    })
                    .text_size(px(10.))
                    .child(format!("{count}")),
            )
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.filter = filter;
                panel.list_scroll.set_offset(Default::default());
                cx.notify();
            }))
            .test_support()
    }

    fn list_empty_state(&self, snapshot: &TaskSnapshot, theme: &Theme) -> AnyElement {
        let message = if snapshot.tasks.is_empty() {
            "暂无任务。可以在总智能体对话中通过 company.task 工具创建和分派任务，然后点击刷新。"
        } else {
            "当前筛选条件下没有任务。"
        };
        v_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .pt(px(64.))
            .pb(px(40.))
            .child(
                Icon::new(IconName::Inbox)
                    .size(px(30.))
                    .text_color(theme.muted_foreground.alpha(0.4)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(message),
            )
            .into_any_element()
    }

    fn page_list_row(
        &self,
        task: &Task,
        snapshot: &TaskSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id();
        let status = task.status();
        let priority = task.priority();
        let priority_tone = priority_color(priority, theme);
        let status_tone = status_color(status, theme);
        let assignee = task.assignee_id().map_or_else(
            || "未分派".to_owned(),
            |id| snapshot.employee_name(id.as_str()),
        );
        let project = task
            .project_id()
            .map(str::to_owned)
            .unwrap_or_else(|| "—".to_owned());
        let updated = relative_time(task.updated_at(), now_millis());
        let mut task_cell = v_flex().flex_1().min_w_0().gap(px(3.)).child(
            h_flex()
                .w_full()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(5.))
                        .px(px(5.))
                        .py(px(1.))
                        .text_size(px(10.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(priority_tone)
                        .bg(priority_tone.alpha(0.12))
                        .child(priority.label()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(task.title().to_owned()),
                ),
        );
        if status == TaskStatus::Blocked {
            let reason = task.blocked_reason().unwrap_or("已阻塞");
            task_cell = task_cell.child(
                div()
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(theme.danger)
                    .child(format!("阻塞原因 · {reason}")),
            );
        } else if let Some(activity) = self.activity_for(task) {
            let color = match activity.status {
                TaskActivityStatus::Running => theme.primary,
                TaskActivityStatus::Completed => theme.success,
                TaskActivityStatus::Error => theme.danger,
            };
            let elapsed = relative_time(activity.at, now_millis());
            let preview = if elapsed.is_empty() {
                activity.preview.clone()
            } else {
                format!("{} · {elapsed}", activity.preview)
            };
            task_cell = task_cell.child(
                div()
                    .truncate()
                    .text_size(px(10.))
                    .text_color(color)
                    .child(preview),
            );
        } else if let Some(event) = task.events().last() {
            task_cell = task_cell.child(
                div()
                    .truncate()
                    .text_size(px(10.))
                    .text_color(theme.muted_foreground)
                    .child(event_summary(event)),
            );
        }
        let row_hover = theme.muted.alpha(0.4);
        h_flex()
            .id(ElementId::Name(
                format!("task-list-row-{}", task.id()).into(),
            ))
            .w_full()
            .gap(px(8.))
            .items_center()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.alpha(0.18))
            .cursor_pointer()
            .hover(move |style| style.bg(row_hover))
            .child(task_cell)
            .child(
                h_flex()
                    .w(px(72.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(5.))
                    .child(div().size(px(7.)).rounded(px(99.)).bg(status_tone))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(status_tone)
                            .child(status_label(status)),
                    ),
            )
            .child(
                div()
                    .w(px(110.))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(assignee),
            )
            .child(
                div()
                    .w(px(86.))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(project),
            )
            .child(
                div()
                    .w(px(104.))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "文档 {} · 变更 {}",
                        task.document_references().len(),
                        task.diffs().len()
                    )),
            )
            .child(
                div()
                    .w(px(76.))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(updated),
            )
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.selected = Some(id);
                panel.notice = None;
                panel.project_check = None;
                panel.detail_scroll.set_offset(Default::default());
                cx.notify();
            }))
            .into_any_element()
    }
}
