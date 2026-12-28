//! Task relation editor: assignee, project and deterministic employee suggestions.

use super::{
    TaskPanel,
    actions::{TaskAction, TaskSnapshot},
};
use crate::company_workbench::model::TaskStatus;
use crate::company_workbench::task::Task;
use crate::company_workbench::task_matching::{self, MatchRequest};
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};

impl TaskPanel {
    pub(super) fn relation_section(
        &self,
        task: &Task,
        snapshot: &TaskSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let task_id = task.id();
        let revision = task.revision();
        let assignee_id = task.assignee_id().map(|id| id.as_str().to_owned());
        let project_id = task.project_id().map(str::to_owned);
        let terminal = task.status().is_terminal();
        let project_editable = matches!(task.status(), TaskStatus::Proposed | TaskStatus::Ready)
            && task.pull_request().is_none();

        let mut card = v_flex()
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
                    .child("负责人 / 项目"),
            );

        let current_assignee = assignee_id
            .as_deref()
            .map_or_else(|| "未分派".to_owned(), |id| snapshot.employee_label(id));
        card = card.child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(format!("当前负责人 · {current_assignee}")),
                )
                .when(terminal, |row| {
                    row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("任务已结束，不能变更"),
                    )
                }),
        );
        if !terminal {
            let mut row = h_flex().w_full().flex_wrap().gap_1();
            let active = assignee_id.is_none();
            row = row.child(self.option_chip(
                "task-set-assignee-none".into(),
                "未分派".into(),
                active,
                cx,
                move |panel, cx| {
                    panel.run_action(TaskAction::Assign(task_id, revision, None), cx);
                },
            ));
            let mut profiles = snapshot.employees.clone();
            profiles.sort_by(|a, b| a.employee_id.cmp(&b.employee_id));
            for profile in profiles {
                let id = profile.employee_id.clone();
                let active = assignee_id.as_deref() == Some(id.as_str());
                row = row.child(self.option_chip(
                    format!("task-set-assignee-{id}"),
                    format!("{} · {}", profile.display_number, profile.name),
                    active,
                    cx,
                    move |panel, cx| {
                        panel.run_action(
                            TaskAction::Assign(task_id, revision, Some(id.clone())),
                            cx,
                        );
                    },
                ));
            }
            card = card.child(row);

            let mut text = task.title().to_owned();
            if let Some(project_id) = task.project_id()
                && let Some(project) = snapshot.projects.get(project_id)
            {
                text.push(' ');
                text.push_str(&project.name);
                text.push(' ');
                text.push_str(&project.description);
            }
            let candidates = task_matching::rank_candidates(
                &snapshot.employees,
                &snapshot.tasks,
                &MatchRequest {
                    text: &text,
                    department: None,
                    preferred_department: None,
                    limit: 6,
                },
            );
            let recommendations: Vec<_> = candidates
                .into_iter()
                .filter(|candidate| {
                    candidate.score > 0
                        && assignee_id.as_deref() != Some(candidate.employee_id.as_str())
                })
                .take(3)
                .collect();
            if !recommendations.is_empty() {
                let mut row = h_flex().w_full().flex_wrap().gap_1().items_center().child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.muted_foreground)
                        .child("推荐"),
                );
                for candidate in recommendations {
                    let id = candidate.employee_id.clone();
                    let reason = candidate
                        .reasons
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "匹配".into());
                    row = row.child(self.option_chip(
                        format!("task-recommend-assignee-{id}"),
                        format!("{} · {} · {reason}", candidate.name, id),
                        false,
                        cx,
                        move |panel, cx| {
                            panel.run_action(
                                TaskAction::Assign(task_id, revision, Some(id.clone())),
                                cx,
                            );
                        },
                    ));
                }
                card = card.child(row);
            }
        }

        let current_project = project_id.as_deref().map_or_else(
            || "无项目".to_owned(),
            |id| match snapshot.projects.get(id) {
                Some(project) => format!("{id} · {}", project.name),
                None => id.to_owned(),
            },
        );
        card = card.child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(format!("当前项目 · {current_project}")),
                )
                .when(!project_editable, |row| {
                    row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("开始后不可更改项目"),
                    )
                }),
        );
        if project_editable {
            let mut row = h_flex().w_full().flex_wrap().gap_1();
            let active = project_id.is_none();
            row = row.child(self.option_chip(
                "task-set-project-none".into(),
                "无项目".into(),
                active,
                cx,
                move |panel, cx| {
                    panel.run_action(TaskAction::SetProject(task_id, revision, None), cx);
                },
            ));
            let choices: Vec<(String, String)> = snapshot
                .project_choices()
                .into_iter()
                .map(|(id, project)| (id.to_owned(), project.name.clone()))
                .collect();
            for (id, name) in choices {
                let active = project_id.as_deref() == Some(id.as_str());
                let next = id.clone();
                row = row.child(self.option_chip(
                    format!("task-set-project-{id}"),
                    format!("{id} · {name}"),
                    active,
                    cx,
                    move |panel, cx| {
                        panel.run_action(
                            TaskAction::SetProject(task_id, revision, Some(next.clone())),
                            cx,
                        );
                    },
                ));
            }
            card = card.child(row);
        }

        card.into_any_element()
    }
}
