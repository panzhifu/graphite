//! Kanban board lanes and task cards for the standalone task page.

use super::{
    TaskPanel, TaskSurface,
    actions::{TaskFilter, TaskSnapshot, event_summary},
    detail::status_color,
    format::{now_millis, relative_time},
    pr::pr_state_label,
    priority_color,
};
use crate::company_workbench::model::{TaskId, TaskStatus};
use crate::company_workbench::task::Task;
use crate::company_workbench::task_activity::TaskActivityStatus;
use gpui_kit::{
    AnyElement, Context, DragMoveEvent, ElementId, FontWeight, IntoElement, ParentElement, Render,
    Styled, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, Theme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::{floating_scrollbar, floating_scrollbar_horizontal};

const LANE_WIDTH: f32 = 268.;

#[derive(Clone)]
pub(super) struct TaskDrag {
    pub(super) id: TaskId,
    title: String,
}

struct TaskDragGhost(String);

impl Render for TaskDragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_color(theme.foreground)
            .shadow_md()
            .text_size(px(11.5))
            .child(self.0.clone())
    }
}

pub(super) fn lane_color(filter: TaskFilter, theme: &Theme) -> gpui_kit::Hsla {
    match filter {
        TaskFilter::All => theme.primary,
        TaskFilter::Todo => status_color(TaskStatus::Ready, theme),
        TaskFilter::InProgress => status_color(TaskStatus::InProgress, theme),
        TaskFilter::Review => status_color(TaskStatus::AwaitingDocumentReview, theme),
        TaskFilter::Completed => status_color(TaskStatus::Completed, theme),
        TaskFilter::Blocked => status_color(TaskStatus::Blocked, theme),
        TaskFilter::Cancelled => status_color(TaskStatus::Cancelled, theme),
    }
}

fn lane_visible(filter: TaskFilter, count: usize) -> bool {
    filter != TaskFilter::Cancelled || count > 0
}

impl TaskPanel {
    fn compact_board(&self) -> bool {
        self.surface == TaskSurface::Embedded
    }

    fn lane_width(&self) -> f32 {
        if self.compact_board() {
            216.
        } else {
            LANE_WIDTH
        }
    }

    pub(super) fn board_view(&self, snapshot: &TaskSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let tasks = self.visible_tasks(snapshot, TaskFilter::All);
        let filtered = self.has_active_filters();
        let gap = if self.compact_board() { 8. } else { 12. };
        let padding = if self.compact_board() { 8. } else { 20. };
        let mut lanes = h_flex()
            .h_full()
            .items_stretch()
            .gap(px(gap))
            .px(px(padding))
            .py(px(if self.compact_board() { 8. } else { 16. }));
        for lane in self.ordered_lanes() {
            let lane_tasks: Vec<&Task> = tasks
                .iter()
                .copied()
                .filter(|task| lane.matches(task.status()))
                .collect();
            if !lane_visible(lane, lane_tasks.len()) {
                continue;
            }
            let index = TaskFilter::LANES
                .iter()
                .position(|item| *item == lane)
                .unwrap_or(0);
            lanes = lanes.child(self.board_lane(index, lane, &lane_tasks, snapshot, filtered, cx));
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("company-task-board")
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.board_scroll)
                    .child(lanes),
            )
            .child(floating_scrollbar_horizontal(&self.board_scroll, cx))
            .into_any_element()
    }

    fn board_lane(
        &self,
        index: usize,
        lane: TaskFilter,
        tasks: &[&Task],
        snapshot: &TaskSnapshot,
        filtered: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let color = lane_color(lane, &theme);
        let count = tasks.len();
        let header = h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(48.))
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .child(div().size(px(9.)).rounded(px(99.)).bg(color))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(lane.label()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(22.))
                    .h(px(22.))
                    .px(px(6.))
                    .rounded(px(99.))
                    .bg(theme.muted.alpha(0.6))
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child(format!("{count}")),
            );
        let mut card_list = v_flex().w_full().gap(px(8.));
        if tasks.is_empty() {
            card_list = card_list.child(
                v_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .pt(px(48.))
                    .pb(px(32.))
                    .child(
                        Icon::new(IconName::Inbox)
                            .size(px(28.))
                            .text_color(theme.muted_foreground.alpha(0.4)),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.muted_foreground.alpha(0.7))
                            .child(if filtered {
                                "无匹配任务"
                            } else {
                                "暂无数据"
                            }),
                    ),
            );
        }
        for task in tasks {
            card_list = card_list.child(self.board_card(task, snapshot, &theme, cx));
        }
        let scroll = &self.lane_scrolls[index];
        let drag_over = self.drag_over == Some(lane);
        let lane_bg = if drag_over {
            theme.primary.alpha(0.1)
        } else {
            theme.muted.alpha(0.22)
        };
        let lane_border = if drag_over {
            theme.primary.alpha(0.75)
        } else {
            theme.transparent
        };
        v_flex()
            .id(ElementId::Name(
                format!("task-lane-{}", lane.label()).into(),
            ))
            .w(px(self.lane_width()))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .rounded(px(16.))
            .border_1()
            .border_color(lane_border)
            .bg(lane_bg)
            .overflow_hidden()
            .on_drag_move(
                cx.listener(move |panel, event: &DragMoveEvent<TaskDrag>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        panel.set_drag_over(Some(lane), cx);
                    } else if panel.drag_over == Some(lane) {
                        panel.set_drag_over(None, cx);
                    }
                }),
            )
            .on_drop(cx.listener(move |panel, source: &TaskDrag, window, cx| {
                panel.drag_over = None;
                panel.request_drop(source.id, lane, window, cx);
            }))
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id(ElementId::Name(
                                format!("task-lane-scroll-{}", lane.label()).into(),
                            ))
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .px(px(10.))
                            .pt(px(2.))
                            .pb(px(12.))
                            .child(card_list),
                    )
                    .child(floating_scrollbar(scroll, cx)),
            )
            .into_any_element()
    }

    fn board_card(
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
        let assignee = task.assignee_id().map_or_else(
            || "未分派".to_owned(),
            |id| snapshot.employee_name(id.as_str()),
        );
        let project = task.project_id().map(str::to_owned);
        let pr = task
            .pull_request()
            .map(|link| format!("PR #{} {}", link.number, pr_state_label(link.state)));
        let hover_border = theme.primary.alpha(0.45);
        let hover_bg = theme.muted.alpha(0.12);
        let updated = relative_time(task.updated_at(), now_millis());
        let drag_title = task.title().to_owned();
        let mut card = v_flex()
            .id(ElementId::Name(
                format!("task-board-card-{}", task.id()).into(),
            ))
            .w_full()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .cursor_pointer()
            .hover(move |style| style.border_color(hover_border).bg(hover_bg))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .items_start()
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
                            .line_clamp(2)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(task.title().to_owned()),
                    ),
            );
        if status == TaskStatus::Blocked {
            let reason = task.blocked_reason().unwrap_or("已阻塞");
            card = card.child(
                h_flex()
                    .w_full()
                    .gap(px(5.))
                    .items_center()
                    .child(div().size(px(6.)).rounded(px(99.)).bg(theme.danger))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(theme.danger)
                            .child(reason.to_owned()),
                    ),
            );
        }
        card = card.child(
            h_flex()
                .w_full()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(assignee),
                )
                .when_some(project, |row, project| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .rounded(px(5.))
                            .px(px(5.))
                            .py(px(1.))
                            .bg(theme.muted.alpha(0.5))
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(project),
                    )
                })
                .when(!updated.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(updated),
                    )
                }),
        );
        let meta = match pr {
            Some(pr) => format!(
                "文档 {} · 变更 {} · {pr}",
                task.document_references().len(),
                task.diffs().len()
            ),
            None => format!(
                "文档 {} · 变更 {}",
                task.document_references().len(),
                task.diffs().len()
            ),
        };
        card = card.child(
            div()
                .truncate()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .child(meta),
        );
        if let Some(activity) = self.activity_for(task) {
            let (icon, color) = match activity.status {
                TaskActivityStatus::Running => (IconName::Activity, theme.primary),
                TaskActivityStatus::Completed => (IconName::CircleCheck, theme.success),
                TaskActivityStatus::Error => (IconName::CircleAlert, theme.danger),
            };
            let elapsed = relative_time(activity.at, now_millis());
            let preview = if elapsed.is_empty() {
                activity.preview.clone()
            } else {
                format!("{} · {elapsed}", activity.preview)
            };
            card = card.child(
                h_flex()
                    .w_full()
                    .gap(px(4.))
                    .items_center()
                    .child(Icon::new(icon).size(px(11.)).text_color(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(color)
                            .child(preview),
                    ),
            );
        } else if let Some(event) = task.events().last() {
            card = card.child(
                h_flex()
                    .w_full()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        Icon::new(IconName::Activity)
                            .size(px(10.))
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(event_summary(event)),
                    ),
            );
        }
        card.on_drag(
            TaskDrag {
                id,
                title: drag_title,
            },
            |drag, _, _, cx| {
                let title = drag.title.clone();
                cx.new(|_| TaskDragGhost(title))
            },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_lane_is_hidden_until_it_has_tasks() {
        assert!(lane_visible(TaskFilter::Todo, 0));
        assert!(lane_visible(TaskFilter::Blocked, 0));
        assert!(!lane_visible(TaskFilter::Cancelled, 0));
        assert!(lane_visible(TaskFilter::Cancelled, 1));
    }
}
