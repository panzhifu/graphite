//! GitHub pull request section rendered inside the task detail view.

use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled,
    component::{ActiveTheme, h_flex, v_flex},
    div, px,
};

use super::{TaskPanel, actions::TaskAction, actions::TaskSnapshot};
use crate::company_workbench::model::{TaskPullRequestState, TaskStatus};
use crate::company_workbench::task::Task;

pub(super) fn pr_state_label(state: TaskPullRequestState) -> &'static str {
    match state {
        TaskPullRequestState::Open => "打开",
        TaskPullRequestState::Merged => "已合并",
        TaskPullRequestState::Closed => "已关闭",
    }
}

fn state_color(state: TaskPullRequestState, theme: &gpui_kit::component::Theme) -> gpui_kit::Hsla {
    match state {
        TaskPullRequestState::Merged => theme.success,
        TaskPullRequestState::Closed => theme.danger,
        TaskPullRequestState::Open => theme.primary,
    }
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(10).collect()
}

impl TaskPanel {
    pub(super) fn pull_request_section(
        &self,
        task: &Task,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = task.id();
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
                    .child("GitHub Pull Request"),
            );

        if let Some(pr) = task.pull_request() {
            let color = state_color(pr.state, &theme);
            section = section.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{}#{}", pr.repository, pr.number)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .rounded(px(6.))
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(10.))
                            .text_color(color)
                            .bg(color.alpha(0.12))
                            .child(pr_state_label(pr.state)),
                    ),
            );
            if !pr.title.trim().is_empty() {
                section = section.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.foreground)
                        .child(pr.title.clone()),
                );
            }
            section = section.child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child(pr.url.clone()),
            );
            let mut meta = format!(
                "{} → {} · {} 提交 · 检查 通过 {} / 失败 {} / 等待 {}",
                pr.head_ref,
                pr.base_ref,
                pr.commit_count,
                pr.checks_passing,
                pr.checks_failing,
                pr.checks_pending
            );
            if pr.draft {
                meta.push_str(" · 草稿");
            }
            if let Some(review) = pr.review_decision.as_deref() {
                meta.push_str(&format!(" · 审阅 {review}"));
            }
            if let Some(merge) = pr.merge_commit.as_deref() {
                meta.push_str(&format!(" · 合并提交 {}", short_sha(merge)));
            }
            section = section.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(meta),
            );
            if !pr.head_sha.is_empty() {
                section = section.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .child(format!("head {}", short_sha(&pr.head_sha))),
                );
            }
            section = section.child(h_flex().w_full().flex_wrap().gap_2().child(
                self.action_button("task-pr-sync", "同步 PR", false, cx, move |panel, cx| {
                    panel.run_action(TaskAction::SyncPullRequest(id), cx)
                }),
            ));
            return section.into_any_element();
        }

        let Some(project) = task
            .project_id()
            .and_then(|project_id| snapshot.projects.get(project_id))
        else {
            section = section.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child("任务未关联项目节点"),
            );
            return section.into_any_element();
        };
        let line = match (&project.github_base, &project.github_head) {
            (Some(base), Some(head)) if base != head => {
                format!("目标仓库 {base} · 来源 {head}（fork）")
            }
            (Some(base), _) => format!("GitHub 仓库 {base}"),
            _ => "项目尚未配置 GitHub 远程仓库（origin/upstream）".to_owned(),
        };
        section = section.child(
            div()
                .text_size(px(11.))
                .text_color(theme.muted_foreground)
                .child(line),
        );
        let can_create = project.github_base.is_some()
            && !task.status().is_terminal()
            && task.status() != TaskStatus::Proposed;
        if can_create {
            section = section.child(h_flex().w_full().flex_wrap().gap_2().child(
                self.action_button(
                    "task-pr-create",
                    "创建 PR",
                    false,
                    cx,
                    move |panel, cx| panel.run_action(TaskAction::CreatePullRequest(id), cx),
                ),
            ));
        }
        section.into_any_element()
    }
}
