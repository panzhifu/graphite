//! PR-style task detail view: metadata, actions, document changes, review and timeline.

use super::{
    TaskPanel,
    actions::{TaskAction, TaskSnapshot},
    priority_color, status_label,
};
use crate::company_workbench::model::{ReviewOutcome, TaskStatus};
use crate::company_workbench::task::Task;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled,
    component::{ActiveTheme, h_flex, input::Input, text::TextView, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

pub(super) fn status_color(
    status: TaskStatus,
    theme: &gpui_kit::component::Theme,
) -> gpui_kit::Hsla {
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
        let priority = task.priority();
        let priority_tone = priority_color(priority, &theme);
        let assignee = task.assignee_id().map_or_else(
            || "未分派".to_owned(),
            |id| snapshot.employee_label(id.as_str()),
        );
        let department = task.department_id().map_or_else(
            || "未设置".to_owned(),
            |id| snapshot.department_label(id.as_str()),
        );
        let updated = super::format::relative_time(task.updated_at(), super::format::now_millis());
        let updated_label = if updated.is_empty() {
            String::new()
        } else {
            format!(" · 更新 {updated}")
        };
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
                                .text_color(priority_tone)
                                .bg(priority_tone.alpha(0.13))
                                .child(format!("优先级 {}", priority.label())),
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
                            "{} · 优先级 {} · 负责人 {} · 部门 {} · revision {}{updated_label}",
                            task.id(),
                            priority.label(),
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
        body = body.child(self.relation_section(task, snapshot, cx));

        let task_id = task.id();
        if let Some(project_id) = task.project_id() {
            let project = snapshot.projects.get(project_id);
            let project_name = project.map(|p| p.name.as_str()).unwrap_or(project_id);
            let project_root = project.map(|p| p.root_path.as_str()).unwrap_or("");
            let is_git =
                project.is_some_and(|p| std::path::Path::new(&p.root_path).join(".git").exists());
            let mut section = v_flex()
                .w_full()
                .gap_2()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .p_3()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("项目 · {project_id} · {project_name}")),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(project_root.to_owned()),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_2()
                        .child(self.action_button(
                            "task-project-check",
                            "检查项目",
                            false,
                            cx,
                            move |panel, cx| panel.run_project_check(task_id, cx),
                        ))
                        .when(is_git, |row| {
                            row.child(self.action_button(
                                "task-project-merge",
                                if task.pull_request().is_some() {
                                    "合并 PR"
                                } else {
                                    "合并项目"
                                },
                                true,
                                cx,
                                move |panel, cx| {
                                    panel.run_action(TaskAction::MergeProject(task_id), cx)
                                },
                            ))
                        }),
                );
            if let Some(check) = &self.project_check {
                let (text, is_error) = match check {
                    Ok(text) => (text.clone(), false),
                    Err(text) => (text.clone(), true),
                };
                section = section.child(
                    div()
                        .w_full()
                        .rounded(px(6.))
                        .bg(theme.muted.alpha(0.3))
                        .p_2()
                        .font_family("monospace")
                        .text_size(px(10.))
                        .text_color(if is_error {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        })
                        .child(text.chars().take(6000).collect::<String>()),
                );
            }
            body = body.child(section);
        }

        body = body.child(self.pull_request_section(task, snapshot, cx));

        let mut changes = v_flex()
            .w_full()
            .gap_2()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("变更文件 · {}", task.diffs().len())),
                    )
                    .when(!task.diffs().is_empty(), |row| {
                        row.child(self.action_button(
                            "task-toggle-markdown",
                            if self.show_rendered {
                                "查看 Diff"
                            } else {
                                "查看渲染 Markdown"
                            },
                            false,
                            cx,
                            |panel, cx| {
                                panel.show_rendered = !panel.show_rendered;
                                cx.notify();
                            },
                        ))
                    }),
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
                    .child("此任务未关联文档（项目任务在使用项目检查/合并流程时可不关联文档）。"),
            );
        }
        for diff in task.diffs() {
            let title = snapshot.title_of(diff.reference);
            let mut file = v_flex()
                .w_full()
                .gap_1()
                .rounded(px(7.))
                .bg(theme.muted.alpha(0.3))
                .p_2()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "v{} → v{}",
                                    diff.before_version, diff.after_version
                                )),
                        ),
                );
            let before = task
                .baseline_markdown()
                .iter()
                .find(|entry| entry.reference == diff.reference)
                .map(|entry| entry.markdown.as_str())
                .unwrap_or("");
            let after = task
                .candidate_markdown()
                .iter()
                .find(|entry| entry.reference == diff.reference)
                .map(|entry| entry.markdown.as_str())
                .unwrap_or("");
            if self.show_rendered {
                if after.trim().is_empty() {
                    file = file.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("渲染 Markdown 不可用（缺少候选内容快照）"),
                    );
                } else {
                    file = file.child(
                        TextView::markdown(
                            ElementId::Name(format!("task-md-{}", task.id()).into()),
                            after.to_owned(),
                        )
                        .selectable(true)
                        .scrollable(false)
                        .w_full()
                        .text_size(px(12.))
                        .text_color(theme.foreground),
                    );
                }
            } else if before.is_empty() && after.is_empty() {
                file = file.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "内容快照不可用 · {} → {}",
                            short_hash(&diff.before_hash),
                            short_hash(&diff.after_hash)
                        )),
                );
            } else {
                let mut diff_box = v_flex()
                    .w_full()
                    .gap_0()
                    .rounded(px(5.))
                    .bg(theme.background)
                    .p_2()
                    .font_family("monospace")
                    .text_size(px(11.));
                for (kind, line) in line_diff(before, after) {
                    let color = match kind {
                        '+' => theme.success,
                        '-' => theme.danger,
                        _ => theme.muted_foreground,
                    };
                    diff_box = diff_box.child(
                        div()
                            .w_full()
                            .text_color(color)
                            .whitespace_nowrap()
                            .child(format!("{kind} {line}")),
                    );
                }
                file = file.child(diff_box);
            }
            changes = changes.child(file);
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
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                v_flex()
                    .id("company-task-detail-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.detail_scroll)
                    .child(body),
            )
            .child(floating_scrollbar(&self.detail_scroll, cx))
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
                        if task.pull_request().is_some() {
                            "接受并合并 PR"
                        } else {
                            "接受"
                        },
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

fn line_diff(before: &str, after: &str) -> Vec<(char, String)> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    if a.len() > 600 || b.len() > 600 {
        let mut out = Vec::new();
        out.push(('-', format!("[before: {} lines]", a.len())));
        for line in a.iter().take(10) {
            out.push(('-', (*line).to_owned()));
        }
        out.push(('+', format!("[after: {} lines]", b.len())));
        for line in b.iter().take(10) {
            out.push(('+', (*line).to_owned()));
        }
        return out;
    }
    let mut dp = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.push((' ', a[i].to_owned()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(('-', a[i].to_owned()));
            i += 1;
        } else {
            out.push(('+', b[j].to_owned()));
            j += 1;
        }
    }
    while i < a.len() {
        out.push(('-', a[i].to_owned()));
        i += 1;
    }
    while j < b.len() {
        out.push(('+', b[j].to_owned()));
        j += 1;
    }
    if out.len() > 600 {
        out.truncate(600);
        out.push((' ', "… diff truncated …".into()));
    }
    out
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(10).collect()
}
