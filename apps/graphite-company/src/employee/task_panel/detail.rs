//! PR-style task detail view: metadata, actions, document changes, review and timeline.

use super::{
    TaskPanel,
    actions::{TaskAction, TaskSnapshot},
    status_label,
};
use crate::company_workbench::model::{ReviewOutcome, TaskStatus};
use crate::company_workbench::task::Task;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled,
    component::{ActiveTheme, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};

fn status_color(status: TaskStatus, theme: &gpui_kit::component::Theme) -> gpui_kit::Hsla {
    match status {
        TaskStatus::Completed => theme.success,
        TaskStatus::Blocked | TaskStatus::Cancelled => theme.danger,
        TaskStatus::InProgress | TaskStatus::AwaitingDocumentReview => theme.primary,
        _ => theme.muted_foreground,
    }
}

fn outcome_label(outcome: ReviewOutcome) -> &'static str {
    match outcome {
        ReviewOutcome::Accepted => "接受",
        ReviewOutcome::Rejected => "拒绝",
        ReviewOutcome::ChangesRequested => "要求修改",
    }
}

impl TaskPanel {
    pub(super) fn detail_view(
        &self,
        task: &Task,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let status = task.status();
        let color = status_color(status, &theme);
        let assignee = task
            .assignee_id()
            .map_or_else(|| "未分派".to_owned(), ToString::to_string);
        let department = task
            .department_id()
            .map_or_else(|| "未设置".to_owned(), ToString::to_string);
        let mut body = v_flex().w_full().gap_3().p_3();

        body = body.child(
            div()
                .w_full()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted.alpha(0.25))
                .p_3()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_start()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(task.title().to_owned()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .rounded(px(7.))
                                .px_2()
                                .py(px(3.))
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color)
                                .bg(color.alpha(0.13))
                                .child(status_label(status)),
                        ),
                )
                .child(
                    div()
                        .mt_2()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{} · 负责人 {} · 部门 {} · revision {}",
                            task.id(),
                            assignee,
                            department,
                            task.revision()
                        )),
                )
                .when_some(task.blocked_reason().map(str::to_owned), |card, reason| {
                    card.child(
                        div()
                            .mt_2()
                            .text_size(px(12.))
                            .text_color(theme.danger)
                            .child(format!("阻塞原因 · {reason}")),
                    )
                }),
        );

        if let Some(notice) = &self.notice {
            let (message, is_error) = match notice {
                Ok(message) => (message.clone(), false),
                Err(message) => (message.clone(), true),
            };
            body = body.child(
                div()
                    .w_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if is_error {
                        theme.danger
                    } else {
                        theme.success
                    })
                    .bg(if is_error {
                        theme.danger.alpha(0.08)
                    } else {
                        theme.success.alpha(0.08)
                    })
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(if is_error {
                        theme.danger
                    } else {
                        theme.success
                    })
                    .child(message),
            );
        }

        body = body.child(self.action_bar(task, cx));

        let mut changes = v_flex()
            .w_full()
            .gap_1()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("变更文件 · {}", task.diffs().len())),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "基线文档 {} 项 · 候选文档 {} 项",
                        task.baseline_pins().len(),
                        task.candidate_pins().len()
                    )),
            );
        if task.document_references().is_empty() {
            changes = changes.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child("此任务未关联文档（完成审阅需要文档引用）。"),
            );
        }
        for diff in task.diffs() {
            let title = snapshot.title_of(diff.reference);
            changes = changes.child(
                div()
                    .w_full()
                    .rounded(px(7.))
                    .bg(theme.muted.alpha(0.3))
                    .px_2()
                    .py_2()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "v{} → v{} · {} → {}",
                                diff.before_version,
                                diff.after_version,
                                short_hash(&diff.before_hash),
                                short_hash(&diff.after_hash),
                            )),
                    ),
            );
        }
        if task.diffs().is_empty() && !task.document_references().is_empty() {
            changes = changes.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child("暂无候选变更（开始并提交审阅后出现文档 diff）。"),
            );
        }
        body = body.child(changes);

        let mut reviews = v_flex()
            .w_full()
            .gap_1()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("审阅记录 · {}", task.review_history().len())),
            );
        if task.review_history().is_empty() {
            reviews = reviews.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child("暂无审阅记录"),
            );
        }
        for decision in task.review_history() {
            let comment = decision.comment().unwrap_or("").trim();
            reviews = reviews.child(
                div()
                    .w_full()
                    .rounded(px(7.))
                    .bg(theme.muted.alpha(0.3))
                    .px_2()
                    .py(px(6.))
                    .child(
                        h_flex().w_full().gap_2().child(
                            div()
                                .flex_1()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!(
                                    "{} · {}",
                                    decision.reviewer_id(),
                                    outcome_label(decision.outcome())
                                )),
                        ),
                    )
                    .when(!comment.is_empty(), |row| {
                        row.child(
                            div()
                                .mt_1()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(comment.to_owned()),
                        )
                    }),
            );
        }
        body = body.child(reviews);

        let mut timeline = v_flex()
            .w_full()
            .gap_1()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("时间线 · {}", task.events().len())),
            );
        for event in task.events() {
            let from = event.from.map(status_label).unwrap_or("创建");
            let actor = event.actor_id.as_deref().unwrap_or("system");
            let note = event
                .note
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(|value| format!(" · {value}"))
                .unwrap_or_default();
            timeline = timeline.child(
                div()
                    .w_full()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "#{} {from} → {} · {actor}{note}",
                        event.sequence,
                        status_label(event.to)
                    )),
            );
        }
        body = body.child(timeline);

        v_flex()
            .id("company-task-detail-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.detail_scroll)
            .child(body)
            .into_any_element()
    }

    fn action_bar(&self, task: &Task, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let status = task.status();
        let id = task.id();
        let mut bar = v_flex()
            .w_full()
            .gap_2()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("操作"),
                    )
                    .when(self.action_busy, |row| {
                        row.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.primary)
                                .child("处理中…"),
                        )
                    }),
            );

        if status == TaskStatus::AwaitingDocumentReview {
            bar = bar.child(Input::new(&self.comment));
        }

        let mut buttons = h_flex().w_full().flex_wrap().gap_2();
        match status {
            TaskStatus::Proposed => {
                buttons = buttons.child(self.action_button(
                    "task-action-ready",
                    "标记就绪",
                    true,
                    cx,
                    move |panel, cx| panel.run_action(TaskAction::MarkReady(id), cx),
                ));
            }
            TaskStatus::Ready => {
                buttons = buttons.child(self.action_button(
                    "task-action-start",
                    "开始任务",
                    true,
                    cx,
                    move |panel, cx| panel.run_action(TaskAction::Start(id), cx),
                ));
            }
            TaskStatus::InProgress => {
                buttons = buttons.child(self.action_button(
                    "task-action-propose",
                    "提交审阅",
                    true,
                    cx,
                    move |panel, cx| panel.run_action(TaskAction::ProposeCompletion(id), cx),
                ));
            }
            TaskStatus::AwaitingDocumentReview => {
                buttons = buttons
                    .child(self.action_button(
                        "task-action-accept",
                        "接受",
                        true,
                        cx,
                        move |panel, cx| {
                            let comment = panel.comment_text(cx);
                            panel.run_action(
                                TaskAction::Review(
                                    id,
                                    ReviewOutcome::Accepted,
                                    (!comment.is_empty()).then_some(comment),
                                ),
                                cx,
                            )
                        },
                    ))
                    .child(self.action_button(
                        "task-action-changes",
                        "要求修改",
                        false,
                        cx,
                        move |panel, cx| {
                            let comment = panel.comment_text(cx);
                            panel.run_action(
                                TaskAction::Review(
                                    id,
                                    ReviewOutcome::ChangesRequested,
                                    (!comment.is_empty()).then_some(comment),
                                ),
                                cx,
                            )
                        },
                    ))
                    .child(self.action_button(
                        "task-action-reject",
                        "拒绝",
                        false,
                        cx,
                        move |panel, cx| {
                            let comment = panel.comment_text(cx);
                            panel.run_action(
                                TaskAction::Review(
                                    id,
                                    ReviewOutcome::Rejected,
                                    (!comment.is_empty()).then_some(comment),
                                ),
                                cx,
                            )
                        },
                    ));
            }
            TaskStatus::Blocked => {
                buttons = buttons.child(self.action_button(
                    "task-action-resume",
                    "恢复任务",
                    true,
                    cx,
                    move |panel, cx| panel.run_action(TaskAction::Resume(id), cx),
                ));
            }
            TaskStatus::Completed | TaskStatus::Cancelled => {}
        }
        if !status.is_terminal() && status != TaskStatus::Blocked {
            buttons = buttons
                .child(self.action_button(
                    "task-action-block",
                    "阻塞",
                    false,
                    cx,
                    move |panel, cx| {
                        let reason = panel.comment_text(cx);
                        if reason.is_empty() {
                            panel.set_notice(Err("请先填写阻塞原因".into()), cx);
                        } else {
                            panel.run_action(TaskAction::Block(id, reason), cx);
                        }
                    },
                ))
                .child(self.action_button(
                    "task-action-cancel",
                    "取消任务",
                    false,
                    cx,
                    move |panel, cx| {
                        let reason = panel.comment_text(cx);
                        if reason.is_empty() {
                            panel.set_notice(Err("请先填写取消原因".into()), cx);
                        } else {
                            panel.run_action(TaskAction::Cancel(id, reason), cx);
                        }
                    },
                ));
        }
        bar.child(buttons)
    }
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(10).collect()
}
